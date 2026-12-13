use axum::Router;
use axum::extract::ConnectInfo;
use axum::response::Response;
use http::{HeaderValue, Version, header};
use hyper::body::{Body, Frame, Incoming, SizeHint};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use hyper_util::server::graceful::GracefulShutdown;
use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, ready};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::Sleep;
use tokio_rustls::TlsAcceptor;
use tower::ServiceExt;

pub struct ServeOptions {
    /// Serve TLS with this config (its ALPN list decides h2 vs http/1.1). `None` serves plaintext
    /// HTTP/1.1 plus h2c with prior knowledge.
    pub tls: Option<Arc<mek_tls::rustls::ServerConfig>>,
    /// How long in-flight connections get to finish after shutdown starts.
    pub shutdown_timeout: Duration,
    pub tls_handshake_timeout: Duration,
}

impl Default for ServeOptions {
    fn default() -> Self {
        ServeOptions { tls: None, shutdown_timeout: Duration::from_secs(10), tls_handshake_timeout: Duration::from_secs(10) }
    }
}

/// Serves `app` on `listener` until `shutdown` resolves, then drains connections for at most
/// `shutdown_timeout`.
pub async fn serve(listener: TcpListener, app: Router, opts: ServeOptions, shutdown: impl Future<Output = ()>) -> io::Result<()> {
    let mut builder = Builder::new(TokioExecutor::new());
    builder.http1().timer(hyper_util::rt::TokioTimer::new()).header_read_timeout(Duration::from_secs(10));
    builder.http2().timer(hyper_util::rt::TokioTimer::new());
    let acceptor = opts.tls.map(TlsAcceptor::from);
    let graceful = GracefulShutdown::new();
    let mut shutdown = std::pin::pin!(shutdown);

    loop {
        let (tcp, peer) = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(conn) => conn,
                Err(e) => {
                    // EMFILE and friends: back off instead of spinning.
                    tracing::warn!(error = %e, "accept failed");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
            () = &mut shutdown => break,
        };
        let _ = tcp.set_nodelay(true);
        let tcp = Lingering { tcp, limit: LINGER, until: None };
        let app = app.clone();
        let builder = builder.clone();
        let acceptor = acceptor.clone();
        let watcher = graceful.watcher();
        let handshake_timeout = opts.tls_handshake_timeout;
        tokio::spawn(async move {
            let svc = hyper::service::service_fn(move |mut req: hyper::Request<Incoming>| {
                req.extensions_mut().insert(ConnectInfo(peer));
                answer(app.clone(), req)
            });
            let result = match acceptor {
                Some(acceptor) => match tokio::time::timeout(handshake_timeout, acceptor.accept(tcp)).await {
                    Ok(Ok(tls)) => watcher.watch(builder.serve_connection(TokioIo::new(tls), svc).into_owned()).await,
                    Ok(Err(e)) => {
                        tracing::debug!(%peer, error = %e, "tls handshake failed");
                        return;
                    }
                    Err(_) => {
                        tracing::debug!(%peer, "tls handshake timed out");
                        return;
                    }
                },
                None => watcher.watch(builder.serve_connection(TokioIo::new(tcp), svc).into_owned()).await,
            };
            if let Err(e) = result {
                tracing::debug!(%peer, error = %e, "connection ended with error");
            }
        });
    }

    drop(listener);
    tokio::select! {
        () = graceful.shutdown() => tracing::info!("all connections drained"),
        () = tokio::time::sleep(opts.shutdown_timeout) => tracing::warn!("shutdown timeout; dropping remaining connections"),
    }
    Ok(())
}

/// Answers one request. HTTP/1.1 can't go on after a body that the handler left unread: hyper then ends the
/// connection, and doesn't say so. This does. Without it the next request is sent on that connection and
/// lost, and behind a proxy it can be another sender's. In HTTP/2 only that request's stream ends.
async fn answer(app: Router, req: hyper::Request<Incoming>) -> Result<Response, Infallible> {
    let http1 = req.version() < Version::HTTP_2;
    let ended = Arc::new(AtomicBool::new(req.body().is_end_stream()));
    let mut answer = app.oneshot(req.map(|body| Watched { body, ended: ended.clone() })).await?;
    if http1 && !ended.load(Ordering::Relaxed) {
        answer.headers_mut().insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    Ok(answer)
}

/// A request's body that notes when it has been read to its end.
struct Watched {
    body: Incoming,
    ended: Arc<AtomicBool>,
}

impl Body for Watched {
    type Data = <Incoming as Body>::Data;
    type Error = hyper::Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let frame = ready!(Pin::new(&mut self.body).poll_frame(cx));
        if frame.is_none() || self.body.is_end_stream() {
            self.ended.store(true, Ordering::Relaxed);
        }
        Poll::Ready(frame)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

/// How long a connection that mek has ended still takes what arrives. One that waits for a request may
/// stay for 10 s, so this gives a stranger nothing more.
const LINGER: Duration = Duration::from_secs(5);

/// A connection that, once mek has sent its last answer and the end, throws away what still arrives until the
/// other side ends too, for at most `limit`. Closing at once would reset it when a body is still on its way,
/// and a reset can cost the sender the answer.
struct Lingering {
    tcp: TcpStream,
    limit: Duration,
    until: Option<Pin<Box<Sleep>>>,
}

impl AsyncRead for Lingering {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_read(cx, buf)
    }
}

impl AsyncWrite for Lingering {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.tcp).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let Lingering { tcp, limit, until } = &mut *self;
        if until.is_none() {
            ready!(Pin::new(&mut *tcp).poll_shutdown(cx))?;
        }
        let until = until.get_or_insert_with(|| Box::pin(tokio::time::sleep(*limit)));
        let mut rest = [0; 4096];
        loop {
            if until.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Ok(()));
            }
            let mut rest = ReadBuf::new(&mut rest);
            let read = ready!(Pin::new(&mut *tcp).poll_read(cx, &mut rest));
            if read.is_err() || rest.filled().is_empty() {
                return Poll::Ready(Ok(()));
            }
        }
    }

    fn poll_write_vectored(mut self: Pin<&mut Self>, cx: &mut Context<'_>, bufs: &[io::IoSlice<'_>]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.tcp).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.tcp.is_write_vectored()
    }
}

/// Resolves on Ctrl-C or SIGTERM.
pub async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = term => {},
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Bytes;
    use axum::routing::post;
    use http::StatusCode;
    use std::net::SocketAddr;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpStream;

    /// `/refuse` answers without looking at the body, `/read` after reading it.
    async fn start() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("an address");
        let app = Router::new()
            .route("/refuse", post(|| async { StatusCode::UNAUTHORIZED }))
            .route("/read", post(|body: Bytes| async move { body.len().to_string() }));
        tokio::spawn(serve(listener, app, ServeOptions::default(), std::future::pending()));
        address
    }

    fn head(path: &str, length: usize) -> String {
        format!("POST {path} HTTP/1.1\r\nhost: mek\r\ncontent-length: {length}\r\n\r\n")
    }

    /// Reads one answer's head, in lower case.
    async fn answer(tcp: &mut TcpStream) -> String {
        let mut out = Vec::new();
        while !out.ends_with(b"\r\n\r\n") {
            out.push(tcp.read_u8().await.expect("an answer"));
        }
        String::from_utf8(out).expect("text").to_ascii_lowercase()
    }

    /// HTTP/1.1 can't go on after a body that nobody read, so the connection ends. The answer has to say so:
    /// otherwise the next request, which can be another sender's behind a proxy, is sent on it and lost.
    #[tokio::test]
    async fn an_answer_before_the_body_says_that_the_connection_ends() {
        let address = start().await;
        let mut tcp = TcpStream::connect(address).await.expect("connect");
        tcp.write_all(head("/refuse", 5).as_bytes()).await.expect("send");
        let refused = answer(&mut tcp).await;
        assert_eq!(tcp.read(&mut [0; 8]).await.expect("the end"), 0, "it did end");
        assert!(refused.starts_with("http/1.1 401 ") && refused.contains("\r\nconnection: close\r\n"), "{refused}");
    }

    /// The other way round: with no body, or one that was read, the connection stays.
    #[tokio::test]
    async fn a_connection_stays_when_nothing_is_left_unread() {
        let mut tcp = TcpStream::connect(start().await).await.expect("connect");
        for (path, body) in [("/refuse", ""), ("/read", "hello"), ("/read", ""), ("/refuse", "")] {
            tcp.write_all((head(path, body.len()) + body).as_bytes()).await.expect("send");
            let answer = answer(&mut tcp).await;
            assert!(!answer.contains("connection: close"), "{path}: {answer}");
            if path == "/read" {
                assert_eq!(tcp.read_u8().await.expect("a length"), b"05"[usize::from(!body.is_empty())]);
            }
        }
    }

    /// A sender that is still busy with the body gets the answer too. Closing while more of it arrives would
    /// reset the connection, and that can throw away an answer which the sender hasn't read yet.
    #[tokio::test]
    async fn the_rest_of_a_body_doesnt_reset_the_connection() {
        let mut tcp = TcpStream::connect(start().await).await.expect("connect");
        tcp.write_all(head("/refuse", 4 << 20).as_bytes()).await.expect("send");
        tcp.readable().await.expect("the answer is there");
        tcp.write_all(&vec![b' '; 4 << 20]).await.expect("the rest is taken");
        assert!(answer(&mut tcp).await.starts_with("http/1.1 401 "));
        assert_eq!(tcp.read(&mut [0; 8]).await.expect("an end without a reset"), 0);
    }
    /// But not for as long as the sender likes.
    #[tokio::test]
    async fn a_sender_that_never_ends_is_cut_off() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let mut stranger = TcpStream::connect(listener.local_addr().expect("an address")).await.expect("connect");
        let mut ours = Lingering { tcp: listener.accept().await.expect("accept").0, limit: Duration::from_millis(20), until: None };
        stranger.write_all(b"still here").await.expect("send");
        // The stranger's side stays open, so only the limit can end this.
        ours.shutdown().await.expect("it ends");
        stranger.write_all(b"and here").await.expect("the stranger never ended");
    }
}

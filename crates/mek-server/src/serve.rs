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
use tokio::sync::watch;
use tokio_rustls::TlsAcceptor;
use tower::ServiceExt;

pub struct ServeOptions {
    /// Serve TLS with this config (its ALPN list decides h2 vs http/1.1). `None` serves plaintext
    /// HTTP/1.1 plus h2c with prior knowledge.
    pub tls: Option<Arc<mek_tls::rustls::ServerConfig>>,
    /// How long in-flight connections get to finish after shutdown starts.
    pub shutdown_timeout: Duration,
    pub tls_handshake_timeout: Duration,
    /// How long a connection with a refused body still takes what arrives, so that its sender gets the answer.
    pub linger: Duration,
    /// How long a connection may wait for a request, or for the rest of one's head: 10 s by default.
    pub head_timeout: Duration,
}

/// How long a connection may wait for a request, or for the rest of one's head. Then it ends without notice, so
/// a proxy must give it up first: Fly's [keeps one for about 4 s], and only with `type = "requests"`, which
/// fly.toml doesn't set. Without that it opens one for each request.
///
/// [keeps one for about 4 s]: https://docs.fly.io/reference/load-balancing
const IDLE: Duration = Duration::from_secs(10);
const FLY_KEEPS: Duration = Duration::from_secs(4);
const _: () = assert!(IDLE.as_secs() >= 2 * FLY_KEEPS.as_secs());

impl Default for ServeOptions {
    fn default() -> Self {
        ServeOptions {
            tls: None,
            shutdown_timeout: Duration::from_secs(10),
            tls_handshake_timeout: Duration::from_secs(10),
            linger: Duration::from_secs(1),
            head_timeout: IDLE,
        }
    }
}

/// Serves `app` on `listener` until `shutdown` resolves, then drains connections for at most
/// `shutdown_timeout`.
pub async fn serve(listener: TcpListener, app: Router, opts: ServeOptions, shutdown: impl Future<Output = ()>) -> io::Result<()> {
    let mut builder = Builder::new(TokioExecutor::new());
    builder.http1().timer(hyper_util::rt::TokioTimer::new()).header_read_timeout(opts.head_timeout);
    builder.http2().timer(hyper_util::rt::TokioTimer::new());
    let acceptor = opts.tls.map(TlsAcceptor::from);
    let graceful = GracefulShutdown::new();
    let (stop, stopping) = watch::channel(false);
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
        let (unread, started) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let tcp = Lingering::new(tcp, unread.clone(), started.clone(), opts.linger, stopping.clone());
        let app = app.clone();
        let builder = builder.clone();
        let acceptor = acceptor.clone();
        let watcher = graceful.watcher();
        let handshake_timeout = opts.tls_handshake_timeout;
        tokio::spawn(async move {
            let svc = hyper::service::service_fn(move |mut req: hyper::Request<Incoming>| {
                started.store(true, Ordering::Relaxed);
                req.extensions_mut().insert(ConnectInfo(peer));
                answer(app.clone(), req, unread.clone())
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
    let _ = stop.send(true);
    tokio::select! {
        () = graceful.shutdown() => tracing::info!("all connections drained"),
        () = tokio::time::sleep(opts.shutdown_timeout) => tracing::warn!("shutdown timeout; dropping remaining connections"),
    }
    Ok(())
}

/// Answers one request, and notes in `unread` that its body was left unread. HTTP/1.1 can't go on after a body that the handler left unread: hyper then ends the
/// connection, and doesn't say so. This does. Without it the next request is sent on that connection and
/// lost, and behind a proxy it can be another sender's. In HTTP/2 only that request's stream ends.
async fn answer(app: Router, req: hyper::Request<Incoming>, unread: Arc<AtomicBool>) -> Result<Response, Infallible> {
    let version = req.version();
    let ended = Arc::new(AtomicBool::new(req.body().is_end_stream()));
    let mut answer = app.oneshot(req.map(|body| Watched { body, ended: ended.clone() })).await?;
    if version < Version::HTTP_2 && !ended.load(Ordering::Relaxed) {
        unread.store(true, Ordering::Relaxed);
        // To HTTP/1.0 hyper would add `keep-alive` to an answer of 1.1.
        *answer.version_mut() = version;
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

/// The most that a connection with a refused body still takes: some more than the body of a delivery that is
/// just too long, so that its sender learns that.
const LINGER_BYTES: usize = 2 * mek_github::MAX_DELIVERY;

/// A connection that ends without a reset after a body was left unread: mek sends the end, then throws away what
/// still arrives until the other side ends too. Closing at once, while more of the body is on its way, would reset
/// the connection, and a reset can cost the sender the answer.
///
/// A stranger can make mek read for nothing with this, so it has a limit of time and one of bytes, and mek
/// doesn't wait for it when it stops.
///
/// Nor does mek wait for a connection whose first request hasn't started when it stops: what has arrived is still
/// read, then the connection ends without an answer, as at the end of [`IDLE`]. hyper ends one that has sent nothing
/// yet, or nothing since its last answer, but it waits for the rest of a first request's head.
struct Lingering {
    tcp: TcpStream,
    /// Whether a body was left unread. Any other connection closes at once.
    unread: Arc<AtomicBool>,
    /// Whether a request has started on this connection.
    started: Arc<AtomicBool>,
    limit: Duration,
    stopping: watch::Receiver<bool>,
    /// Until mek stops.
    stop: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
    /// How many bytes it still takes.
    room: usize,
    /// Set once the end is sent: the time is over, or mek stops.
    until: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
}

impl Lingering {
    fn new(
        tcp: TcpStream,
        unread: Arc<AtomicBool>,
        started: Arc<AtomicBool>,
        limit: Duration,
        stopping: watch::Receiver<bool>,
    ) -> Lingering {
        let mut stopped = stopping.clone();
        let stop = Box::pin(async move { drop(stopped.wait_for(|stop| *stop).await) });
        Lingering { tcp, unread, started, limit, stopping, stop: Some(stop), room: LINGER_BYTES, until: None }
    }

    fn stopped(&mut self, cx: &mut Context<'_>) -> bool {
        if let Some(stop) = &mut self.stop {
            if stop.as_mut().poll(cx).is_pending() {
                return false;
            }
            self.stop = None;
        }
        true
    }
}

impl AsyncRead for Lingering {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let read = Pin::new(&mut this.tcp).poll_read(cx, buf);
        if read.is_pending() && !this.started.load(Ordering::Relaxed) && this.stopped(cx) {
            // The end of the stream.
            return Poll::Ready(Ok(()));
        }
        read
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
        let this = &mut *self;
        let until = match &mut this.until {
            Some(until) => until,
            none => {
                ready!(Pin::new(&mut this.tcp).poll_shutdown(cx))?;
                if !this.unread.load(Ordering::Relaxed) {
                    return Poll::Ready(Ok(()));
                }
                let (limit, mut stopping) = (this.limit, this.stopping.clone());
                none.insert(Box::pin(async move {
                    let _ = tokio::time::timeout(limit, stopping.wait_for(|stop| *stop)).await;
                }))
            }
        };
        let mut rest = [0; 4096];
        while this.room > 0 && until.as_mut().poll(cx).is_pending() {
            let mut rest = ReadBuf::new(&mut rest);
            let read = ready!(Pin::new(&mut this.tcp).poll_read(cx, &mut rest));
            if read.is_err() || rest.filled().is_empty() {
                break;
            }
            this.room = this.room.saturating_sub(rest.filled().len());
        }
        // Whoever asks again is told the same.
        this.room = 0;
        Poll::Ready(Ok(()))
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

    /// So long that no test gets there.
    const NEVER: Duration = Duration::from_hours(1);

    async fn start() -> SocketAddr {
        start_until(std::future::pending()).await.0
    }

    /// `/refuse` answers without looking at the body, `/read` after reading it. No limit of time helps a test.
    async fn start_until(stop: impl Future<Output = ()> + Send + 'static) -> (SocketAddr, tokio::task::JoinHandle<io::Result<()>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("an address");
        let app = Router::new()
            .route("/refuse", post(|| async { StatusCode::UNAUTHORIZED }))
            .route("/read", post(|body: Bytes| async move { body.len().to_string() }));
        let opts = ServeOptions { shutdown_timeout: NEVER, linger: NEVER, head_timeout: NEVER, ..ServeOptions::default() };
        (address, tokio::spawn(serve(listener, app, opts, stop)))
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
        let body = vec![b' '; mek_github::MAX_DELIVERY + 1];
        tcp.write_all(head("/refuse", body.len()).as_bytes()).await.expect("send");
        tcp.readable().await.expect("the answer is there");
        tcp.write_all(&body).await.expect("the rest is taken");
        assert!(answer(&mut tcp).await.starts_with("http/1.1 401 "));
        assert_eq!(tcp.read(&mut [0; 8]).await.expect("an end without a reset"), 0);
    }
    /// Both ends of a connection that had a body left unread.
    async fn lingering(limit: Duration) -> (TcpStream, Lingering, watch::Sender<bool>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let stranger = TcpStream::connect(listener.local_addr().expect("an address")).await.expect("connect");
        let (stop, stopping) = watch::channel(false);
        let (tcp, unread) = (listener.accept().await.expect("accept").0, Arc::new(AtomicBool::new(true)));
        (stranger, Lingering::new(tcp, unread, Arc::new(AtomicBool::new(true)), limit, stopping), stop)
    }

    /// A generous limit for what should take no time.
    async fn soon<T>(what: &str, work: impl Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(30), work).await.unwrap_or_else(|_| panic!("{what} takes too long"))
    }

    #[tokio::test]
    async fn a_sender_that_never_ends_is_cut_off() {
        // It says nothing more: the time is the limit.
        let (_stranger, mut ours, _stop) = lingering(Duration::from_millis(20)).await;
        soon("a silent sender", ours.shutdown()).await.expect("it ends");
        soon("the same again", ours.shutdown()).await.expect("it has ended");
        // It sends as much as it can: the bytes are.
        let (mut stranger, mut ours, _stop) = lingering(NEVER).await;
        let flood = tokio::spawn(async move { while stranger.write_all(&[b' '; 8 << 10]).await.is_ok() {} });
        soon("a flood", ours.shutdown()).await.expect("it ends");
        drop(ours);
        soon("the reset", flood).await.expect("the flood");
    }

    /// mek stops at once, whether a client is idle and never closes or a refused one still has a body to send.
    #[tokio::test]
    async fn clients_that_never_close_dont_hold_up_a_stop() {
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let (address, server) = start_until(async move { drop(stopped.await) }).await;
        let mut clients = Vec::new();
        for (path, length) in [("/read", 0), ("/refuse", 5), ("/read", 0)] {
            let mut tcp = TcpStream::connect(address).await.expect("connect");
            tcp.write_all(head(path, length).as_bytes()).await.expect("send");
            answer(&mut tcp).await;
            clients.push(tcp);
        }
        stop.send(()).expect("the server runs");
        soon("the stop", server).await.expect("the server").expect("no error");
    }

    /// Half of a head holds up no stop, the first request's (`a`) or a later one's (`b`). Whether or not `a`'s
    /// bytes were read before the stop, its connection ends without an answer.
    #[tokio::test]
    async fn half_a_head_doesnt_hold_up_a_stop() {
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let (address, server) = start_until(async move { drop(stopped.await) }).await;
        let half = "POST /read HTTP/1.1\r\nhost: mek\r\n";
        let mut a = TcpStream::connect(address).await.expect("connect");
        a.write_all(half.as_bytes()).await.expect("send");
        let mut b = TcpStream::connect(address).await.expect("connect");
        b.write_all((head("/read", 0) + half).as_bytes()).await.expect("send");
        assert!(answer(&mut b).await.starts_with("http/1.1 200 "));
        let mut c = TcpStream::connect(address).await.expect("connect");
        c.write_all(head("/read", 0).as_bytes()).await.expect("send");
        assert!(answer(&mut c).await.starts_with("http/1.1 200 "));
        stop.send(()).expect("the server runs");
        soon("the stop", server).await.expect("the server").expect("no error");
        // It ends without an answer.
        assert_eq!(soon("the end", a.read(&mut [0; 8])).await.unwrap_or(0), 0);
    }

    /// A request whose head is complete still gets its answer when mek stops, here one that waits for its body.
    #[tokio::test]
    async fn a_stop_waits_for_a_request_in_progress() {
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let (address, server) = start_until(async move { drop(stopped.await) }).await;
        let mut tcp = TcpStream::connect(address).await.expect("connect");
        let head = head("/read", 5).replace("host: mek", "host: mek\r\nexpect: 100-continue");
        tcp.write_all(head.as_bytes()).await.expect("send");
        // The handler asks for the body.
        assert!(answer(&mut tcp).await.starts_with("http/1.1 100 "));
        stop.send(()).expect("the server runs");
        // mek has stopped once it takes no new connection.
        soon("the stop", async { while TcpStream::connect(address).await.is_ok() {} }).await;
        tcp.write_all(b"hello").await.expect("the body");
        let read = answer(&mut tcp).await;
        assert!(read.starts_with("http/1.1 200 ") && read.contains("connection: close"), "{read}");
        assert_eq!(tcp.read_u8().await.expect("the length"), b'5');
        soon("the stop", server).await.expect("the server").expect("no error");
    }

    /// Only a body left unread needs the wait, not the end of an idle connection.
    #[tokio::test]
    async fn a_connection_without_an_unread_body_closes_at_once() {
        let (_client, mut ours, _stop) = lingering(NEVER).await;
        ours.unread.store(false, Ordering::Relaxed);
        soon("the close", ours.shutdown()).await.expect("it ends");
    }

    /// HTTP/1.0 keeps a connection only if both sides ask for it, so an answer that says both is wrong.
    #[tokio::test]
    async fn an_old_client_is_told_only_that_the_connection_ends() {
        let mut tcp = TcpStream::connect(start().await).await.expect("connect");
        let head = head("/refuse", 5).replace("HTTP/1.1", "HTTP/1.0").replace("host: mek", "host: mek\r\nconnection: keep-alive");
        tcp.write_all(head.as_bytes()).await.expect("send");
        let refused = answer(&mut tcp).await;
        let connection: Vec<&str> = refused.lines().filter(|l| l.starts_with("connection:")).collect();
        assert_eq!(connection, ["connection: close"], "{refused}");
        assert_eq!(tcp.read(&mut [0; 8]).await.expect("the end"), 0);
    }
}

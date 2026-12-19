//! The remote cache's proxy (#59): a unix socket in the job's home that `mek job` serves from outside the
//! command's network namespace, forwarding each gRPC call to grotz over Fly's private network.
//!
//! A path socket is a file, so the command reaches it with no network of its own. Every call gets the
//! spec's headers (grotz's key and the client's name), replacing any the job sent by those names, so the
//! job never holds the key and can't speak as another client. `UpdateActionResult` is answered
//! `PERMISSION_DENIED` here unless the spec allows it: a pull request reads the cache and never writes
//! what its build produced.
//!
//! One HTTP/2 connection upstream carries every call, with adaptive flow-control windows: a cache hit
//! is a blob download, and HTTP/2's default 64 KiB window would hold it to one window per round trip.

use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context as _;
use bytes::Bytes;
use http::{HeaderName, HeaderValue, Request, Response, Uri, header};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt as _, Empty};
use hyper::body::Incoming;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioIo};
use mek_machines::grotz::RemoteCache;

type Body = BoxBody<Bytes, hyper::Error>;

/// The path's suffix of the one call a job may not make unless its spec allows it.
const UPDATE_ACTION_RESULT: &str = "/UpdateActionResult";

/// gRPC's status codes this proxy answers with.
const PERMISSION_DENIED: u8 = 7;
const INTERNAL: u8 = 13;
const UNAVAILABLE: u8 = 14;

/// The proxy while it runs: dropping it stops it and removes its socket.
pub(super) struct Proxy {
    task: tokio::task::JoinHandle<()>,
    path: PathBuf,
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.task.abort();
        if let Err(e) = std::fs::remove_file(&self.path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(error = %e, "the remote cache's socket wasn't removed");
        }
    }
}

/// Serves `remote` at `path` until the [`Proxy`] is dropped.
#[cfg(unix)]
pub(super) fn serve(remote: &RemoteCache, path: &Path) -> anyhow::Result<Proxy> {
    use std::os::unix::fs::PermissionsExt as _;

    let forward = Arc::new(Forward::new(remote)?);
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(anyhow::Error::new(e).context("an old socket")),
        _ => {}
    }
    let listener = tokio::net::UnixListener::bind(path).with_context(|| format!("binding {}", path.display()))?;
    // The command runs as the job's user: it connects; its home is its own, so no one else reaches it.
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))?;
    let task = tokio::spawn(async move {
        loop {
            let stream = match listener.accept().await {
                Ok((stream, _)) => stream,
                Err(e) => {
                    tracing::warn!(error = %e, "the remote cache's socket stopped accepting");
                    return;
                }
            };
            let forward = forward.clone();
            tokio::spawn(async move {
                let service = hyper::service::service_fn(move |req| {
                    let forward = forward.clone();
                    async move { Ok::<_, Infallible>(forward.call(req).await) }
                });
                let mut builder = hyper::server::conn::http2::Builder::new(TokioExecutor::new());
                builder.adaptive_window(true);
                if let Err(e) = builder.serve_connection(TokioIo::new(stream), service).await {
                    tracing::debug!(error = %e, "a remote cache connection ended");
                }
            });
        }
    });
    Ok(Proxy { task, path: path.to_path_buf() })
}

#[cfg(not(unix))]
pub(super) fn serve(_remote: &RemoteCache, _path: &Path) -> anyhow::Result<Proxy> {
    anyhow::bail!("a remote cache needs a unix socket, which this host lacks")
}

/// How long [`answers`] waits for the upstream.
const PROBE: std::time::Duration = std::time::Duration::from_secs(5);

/// Whether the upstream answers a gRPC call at all, within [`PROBE`]: `GetCapabilities` over one HTTP/2
/// connection, with the spec's headers. Any HTTP answer counts; a refused, reset or silent connection
/// doesn't, and says why. Bazel stops a build whose remote cache won't answer that call, so a job asks first.
pub(super) async fn answers(remote: &RemoteCache) -> Result<(), String> {
    let call = async {
        let stream = tokio::net::TcpStream::connect(&remote.upstream).await.map_err(|e| format!("connecting: {e}"))?;
        let (mut send, connection) =
            hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(stream)).await.map_err(|e| format!("HTTP/2: {e}"))?;
        tokio::spawn(connection);
        let mut req = Request::post(format!("http://{}/build.bazel.remote.execution.v2.Capabilities/GetCapabilities", remote.upstream))
            .header(header::CONTENT_TYPE, "application/grpc")
            .header(header::TE, "trailers")
            .body(Empty::<Bytes>::new())
            .map_err(|e| e.to_string())?;
        for (name, value) in &remote.headers {
            if let (Ok(name), Ok(mut value)) = (HeaderName::try_from(name.as_str()), HeaderValue::try_from(value.as_str())) {
                value.set_sensitive(true);
                req.headers_mut().insert(name, value);
            }
        }
        send.send_request(req).await.map(|_| ()).map_err(|e| format!("the call: {e}"))
    };
    tokio::time::timeout(PROBE, call).await.unwrap_or_else(|_| Err(format!("no answer in {} s", PROBE.as_secs())))
}

/// Where calls go and what they carry.
struct Forward {
    client: Client<HttpConnector, Incoming>,
    authority: String,
    headers: Vec<(HeaderName, HeaderValue)>,
    action_results: bool,
}

impl Forward {
    fn new(remote: &RemoteCache) -> anyhow::Result<Forward> {
        let headers = remote
            .headers
            .iter()
            .map(|(name, value)| {
                let name = HeaderName::try_from(name.as_str()).with_context(|| format!("the header name {name}"))?;
                let mut value = HeaderValue::try_from(value.as_str()).with_context(|| format!("the value of {name}"))?;
                value.set_sensitive(true);
                Ok((name, value))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let mut connector = HttpConnector::new();
        connector.set_nodelay(true);
        let client = Client::builder(TokioExecutor::new()).http2_only(true).http2_adaptive_window(true).build(connector);
        Ok(Forward { client, authority: remote.upstream.clone(), headers, action_results: remote.action_results })
    }

    async fn call(&self, mut req: Request<Incoming>) -> Response<Body> {
        if !self.action_results && req.uri().path().ends_with(UPDATE_ACTION_RESULT) {
            return grpc_status(PERMISSION_DENIED, "mek: this job reads the remote cache and writes no action results");
        }
        let path = req.uri().path_and_query().map_or("/", |p| p.as_str());
        let Ok(uri) = Uri::try_from(format!("http://{}{path}", self.authority)) else {
            return grpc_status(INTERNAL, "mek: a call's path isn't a URI path");
        };
        *req.uri_mut() = uri;
        for (name, value) in &self.headers {
            req.headers_mut().insert(name.clone(), value.clone());
        }
        match self.client.request(req).await {
            Ok(response) => response.map(http_body_util::BodyExt::boxed),
            Err(e) => {
                tracing::warn!(error = %e, upstream = self.authority, "the remote cache didn't answer");
                grpc_status(UNAVAILABLE, "mek: the remote cache didn't answer")
            }
        }
    }
}

/// A trailers-only gRPC answer: HTTP 200 with the status in its headers.
fn grpc_status(code: u8, message: &'static str) -> Response<Body> {
    let mut response = Response::new(Empty::new().map_err(|never| match never {}).boxed());
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/grpc"));
    headers.insert(HeaderName::from_static("grpc-status"), HeaderValue::from(u16::from(code)));
    headers.insert(HeaderName::from_static("grpc-message"), HeaderValue::from_static(message));
    response
}

#[cfg(all(test, unix))]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use http_body_util::Full;

    use super::*;

    /// An upstream that answers every call with what it was sent: the path and the grotz headers.
    async fn upstream(calls: Arc<AtomicUsize>) -> std::net::SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let at = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let calls = calls.clone();
                tokio::spawn(async move {
                    let service = hyper::service::service_fn(move |req: Request<Incoming>| {
                        calls.fetch_add(1, Ordering::SeqCst);
                        let seen = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok()).unwrap_or("-").to_owned();
                        let body = format!("{} {} {}", req.uri().path(), seen("x-grotz-key"), seen("x-grotz-client"));
                        async move { Ok::<_, Infallible>(Response::new(Full::new(Bytes::from(body)))) }
                    });
                    let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        });
        at
    }

    async fn call(path: &Path, method: &str) -> Response<Incoming> {
        let stream = tokio::net::UnixStream::connect(path).await.expect("connect");
        let (mut send, connection) =
            hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(stream)).await.expect("handshake");
        tokio::spawn(connection);
        let req = Request::post(format!("http://mek-cache/build.bazel.remote.execution.v2.ActionCache/{method}"))
            .header("x-grotz-key", "forged")
            .header("content-type", "application/grpc")
            .body(Empty::<Bytes>::new())
            .expect("request");
        send.send_request(req).await.expect("answer")
    }

    #[tokio::test]
    async fn calls_carry_mek_s_headers_and_a_pull_request_writes_no_action_result() {
        let calls = Arc::new(AtomicUsize::new(0));
        let at = upstream(calls.clone()).await;
        let scratch = mek_testkit::Scratch::short("grotz-proxy");
        let socket = scratch.path().join("cache.sock");
        let remote = RemoteCache {
            upstream: at.to_string(),
            headers: BTreeMap::from([
                ("x-grotz-client".to_owned(), "acme/app/mek".to_owned()),
                ("x-grotz-key".to_owned(), "real".to_owned()),
            ]),
            action_results: false,
        };
        let proxy = serve(&remote, &socket).expect("serve");

        let read = call(&socket, "GetActionResult").await;
        let body = read.into_body().collect().await.expect("body").to_bytes();
        assert_eq!(body, "/build.bazel.remote.execution.v2.ActionCache/GetActionResult real acme/app/mek");

        let write = call(&socket, "UpdateActionResult").await;
        assert_eq!(write.headers().get("grpc-status").map(HeaderValue::as_bytes), Some(&b"7"[..]));
        assert_eq!(calls.load(Ordering::SeqCst), 1, "the refused call never reached upstream");

        drop(proxy);
        assert!(!socket.exists(), "the socket goes with the proxy");
    }

    #[tokio::test]
    async fn a_job_asks_whether_the_upstream_answers_before_building_with_it() {
        let at = upstream(Arc::new(AtomicUsize::new(0))).await;
        let up = RemoteCache { upstream: at.to_string(), headers: BTreeMap::new(), action_results: false };
        assert_eq!(answers(&up).await, Ok(()));
        let free = std::net::TcpListener::bind("127.0.0.1:0").expect("bind").local_addr().expect("addr");
        let down = RemoteCache { upstream: free.to_string(), headers: BTreeMap::new(), action_results: false };
        assert!(answers(&down).await.is_err());
    }

    #[tokio::test]
    async fn an_unreachable_upstream_is_unavailable_not_a_hang() {
        let scratch = mek_testkit::Scratch::short("grotz-proxy-down");
        let socket = scratch.path().join("cache.sock");
        // A port nothing listens on: bound, then released.
        let free = std::net::TcpListener::bind("127.0.0.1:0").expect("bind").local_addr().expect("addr");
        let remote = RemoteCache { upstream: free.to_string(), headers: BTreeMap::new(), action_results: false };
        let _proxy = serve(&remote, &socket).expect("serve");
        let answer = call(&socket, "GetActionResult").await;
        assert_eq!(answer.headers().get("grpc-status").map(HeaderValue::as_bytes), Some(&b"14"[..]));
    }
}

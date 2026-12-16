//! The daemon intake routes on the public router: three `POST` endpoints behind a bearer token, so a
//! local `mek daemon` can send the content hashes of its tracked changes, upload only the files the
//! server lacks, and record the change manifest (slice 1 of #44/#45; docs/design.md, "Work that isn't
//! pushed").
//!
//! Every route checks the token in constant time before it reads a byte of the body, is rate-limited
//! (one bounded token bucket for all three), and rejects oversized bodies early from `Content-Length`
//! and again on the read. The store is content-addressed and idempotent; quota and retention are
//! enforced there and pruned opportunistically on a recorded change, never on a timer.

use crate::error::ApiError;
use crate::state::AppState;
use crate::unpushed::{self, MAX_BLOB, MAX_FILES, Manifest, RETENTION, Unpushed};
use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use mek_core::ratelimit::Bucket;
use serde::Deserialize;
use serde_json::json;
use std::fmt;
use std::sync::Arc;

/// The longest `{"hashes": [...]}` body: 64 KiB, at most [`MAX_FILES`] hashes.
const MAX_MISSING_JSON: usize = 64 << 10;

/// The longest manifest body: 1 MiB.
const MAX_CHANGE_JSON: usize = 1 << 20;

/// How many requests a second the daemon routes allow, and how many at once (one bucket for all three).
const RATE: f64 = 10.0;
const BURST: u32 = 20;

/// The bearer token the daemon routes ask for. It never appears in a log, error, `Debug` or response.
pub struct DaemonToken(String);

impl DaemonToken {
    pub fn new(token: String) -> Self {
        DaemonToken(token)
    }

    /// Whether `presented` is the token, compared in constant time.
    #[expect(deprecated, reason = "the brief requires ring's constant-time comparison; ring 0.17 has no replacement yet")]
    pub fn verify(&self, presented: &[u8]) -> bool {
        ring::constant_time::verify_slices_are_equal(self.0.as_bytes(), presented).is_ok()
    }
}

impl fmt::Debug for DaemonToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DaemonToken(..)")
    }
}

/// The state the daemon routes carry: the token, the store, and the shared rate limiter.
pub struct Daemon {
    pub(crate) token: DaemonToken,
    pub(crate) store: Arc<dyn Unpushed>,
    pub(crate) limiter: Bucket,
}

impl Daemon {
    /// Builds the routes' state from a token and a store, with a rate limiter on `clock`.
    pub fn new(token: DaemonToken, store: Arc<dyn Unpushed>, clock: mek_core::clock::SharedClock) -> Self {
        Daemon { token, store, limiter: Bucket::new(RATE, BURST, clock) }
    }
}

fn unauthorized() -> Response {
    ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", "the bearer token is missing or wrong").into_response()
}

fn malformed(message: impl Into<String>) -> Response {
    ApiError::new(StatusCode::BAD_REQUEST, "malformed", message).into_response()
}

fn too_large(what: &'static str) -> Response {
    ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", format!("{what} is over the limit")).into_response()
}

fn unprocessable(message: impl Into<String>) -> Response {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "unprocessable", message).into_response()
}

fn rate_limited() -> Response {
    ApiError::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited", "too many daemon requests; wait a moment").into_response()
}

fn store_error(error: unpushed::Error) -> Response {
    match error {
        unpushed::Error::Refused(message) => malformed(message),
        unpushed::Error::Missing(hash) => unprocessable(format!("the manifest names blob {hash}, which isn't stored")),
        unpushed::Error::Quota(message) => unprocessable(message),
        unpushed::Error::Store(message) => {
            tracing::warn!(error = %message, "daemon: the unpushed store failed");
            ApiError::internal("the unpushed store failed; see the log").into_response()
        }
    }
}

/// Checks the token before anything else, returning the daemon state. The route isn't registered without
/// one, so `None` here is a 404, not a 401.
fn daemon<'a>(state: &'a AppState, headers: &HeaderMap) -> Result<&'a Daemon, Response> {
    let Some(daemon) = &state.0.daemon else { return Err(ApiError::not_found().into_response()) };
    let presented = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
    if presented.is_some_and(|p| daemon.token.verify(p.as_bytes())) { Ok(daemon) } else { Err(unauthorized()) }
}

/// The `Content-Length` header, if it parses.
fn content_length(headers: &HeaderMap) -> Option<usize> {
    headers.get(header::CONTENT_LENGTH).and_then(|v| std::str::from_utf8(v.as_bytes()).ok()).and_then(|s| s.parse::<usize>().ok())
}

/// Whether `text` is exactly 64 lowercase hex digits.
fn is_hex64(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Lowercase hex of `bytes`.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Body of `POST /daemon/blobs/missing`.
#[derive(Deserialize)]
struct MissingRequest {
    hashes: Vec<String>,
}

/// `POST /daemon/blobs/missing`: which of the asked hashes the store doesn't have.
pub(crate) async fn missing(State(state): State<AppState>, headers: HeaderMap, body: Body) -> Response {
    let daemon = match daemon(&state, &headers) {
        Ok(daemon) => daemon,
        Err(response) => return response,
    };
    if !daemon.limiter.allow() {
        return rate_limited();
    }
    if content_length(&headers).is_some_and(|length| length > MAX_MISSING_JSON) {
        return too_large("the hashes JSON");
    }
    let Ok(bytes) = axum::body::to_bytes(body, MAX_MISSING_JSON).await else {
        return too_large("the hashes JSON");
    };
    let request: MissingRequest = match serde_json::from_slice(&bytes) {
        Ok(request) => request,
        Err(_) => return malformed("the body isn't {\"hashes\": [...]}"),
    };
    if request.hashes.len() > MAX_FILES {
        return malformed(format!("at most {MAX_FILES} hashes"));
    }
    if let Some(hash) = request.hashes.iter().find(|hash| !is_hex64(hash)) {
        return malformed(format!("a hash isn't 64 lowercase hex digits: {hash:?}"));
    }
    match daemon.store.missing(&request.hashes).await {
        Ok(missing) => Json(json!({"missing": missing})).into_response(),
        Err(error) => store_error(error),
    }
}

/// `POST /daemon/blobs/{hash}`: stores the raw bytes, addressed by their SHA-256, idempotently.
pub(crate) async fn put_blob(State(state): State<AppState>, Path(hash): Path<String>, headers: HeaderMap, body: Body) -> Response {
    let daemon = match daemon(&state, &headers) {
        Ok(daemon) => daemon,
        Err(response) => return response,
    };
    if !daemon.limiter.allow() {
        return rate_limited();
    }
    if !is_hex64(&hash) {
        return malformed("the blob hash in the path isn't 64 lowercase hex digits");
    }
    if content_length(&headers).is_some_and(|length| length > MAX_BLOB) {
        return too_large("the blob");
    }
    let Ok(bytes) = axum::body::to_bytes(body, MAX_BLOB).await else {
        return too_large("the blob");
    };
    if hex(&unpushed::sha256(&bytes)) != hash {
        return unprocessable("the bytes' SHA-256 isn't the hash");
    }
    let now = state.0.clock.unix();
    match daemon.store.put_blob(&hash, &bytes, now).await {
        Ok(()) => Json(json!({"stored": true})).into_response(),
        Err(error) => store_error(error),
    }
}

/// `POST /daemon/changes`: validates and records a versioned manifest, idempotently.
pub(crate) async fn change(State(state): State<AppState>, headers: HeaderMap, body: Body) -> Response {
    let daemon = match daemon(&state, &headers) {
        Ok(daemon) => daemon,
        Err(response) => return response,
    };
    if !daemon.limiter.allow() {
        return rate_limited();
    }
    if content_length(&headers).is_some_and(|length| length > MAX_CHANGE_JSON) {
        return too_large("the manifest");
    }
    let Ok(bytes) = axum::body::to_bytes(body, MAX_CHANGE_JSON).await else {
        return too_large("the manifest");
    };
    let manifest = match Manifest::parse(&bytes) {
        Ok(manifest) => manifest,
        Err(error) => return malformed(error.to_string()),
    };
    let now = state.0.clock.unix();
    match daemon.store.record(&manifest, now).await {
        Ok(id) => {
            // Prune old changes and their orphaned blobs on a write, never on a timer.
            if let Err(error) = daemon.store.prune(now, RETENTION).await {
                tracing::warn!(error = %error, "daemon: pruning the unpushed store failed");
            }
            Json(json!({"accepted": true, "id": id})).into_response()
        }
        Err(error) => store_error(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;
    use crate::unpushed::MemUnpushed;
    use axum::Router;
    use serde_json::Value;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;
    use tower::ServiceExt as _;

    /// A store that counts `record` calls and returns the change id from a counter.
    struct Counting {
        calls: AtomicU64,
    }

    impl Unpushed for Counting {
        fn missing<'a>(&'a self, hashes: &'a [String]) -> mek_core::cache::BoxFut<'a, Result<Vec<String>, unpushed::Error>> {
            Box::pin(async move { Ok(hashes.to_vec()) })
        }

        fn put_blob<'a>(
            &'a self,
            _hash: &'a str,
            _bytes: &'a [u8],
            _now: Duration,
        ) -> mek_core::cache::BoxFut<'a, Result<(), unpushed::Error>> {
            Box::pin(async move { Ok(()) })
        }

        fn record<'a>(
            &'a self,
            _manifest: &'a Manifest,
            _now: Duration,
        ) -> mek_core::cache::BoxFut<'a, Result<unpushed::ChangeId, unpushed::Error>> {
            Box::pin(async move { Ok(i64::try_from(self.calls.fetch_add(1, Ordering::SeqCst)).expect("a test's id") + 1) })
        }

        fn prune(&self, _now: Duration, _older_than: Duration) -> mek_core::cache::BoxFut<'_, Result<usize, unpushed::Error>> {
            Box::pin(async move { Ok(0) })
        }
    }

    fn app() -> Router {
        let clock: mek_core::clock::SharedClock = Arc::new(mek_core::clock::Fake::default());
        let store: Arc<dyn Unpushed> = Arc::new(Counting { calls: AtomicU64::new(0) });
        let daemon = Daemon::new(DaemonToken::new("secret".into()), store, clock.clone());
        let state = AppState::new(Config { daemon: Some(daemon), ..Config::default() });
        crate::router(state)
    }

    /// A router with a real in-memory store, and the clock it was built with.
    fn store_app() -> (Router, mek_core::clock::SharedClock) {
        let clock: mek_core::clock::SharedClock = Arc::new(mek_core::clock::Fake::default());
        let store: Arc<dyn Unpushed> = Arc::new(MemUnpushed::new());
        let daemon = Daemon::new(DaemonToken::new("secret".into()), store, clock.clone());
        let state = AppState::new(Config { daemon: Some(daemon), clock: clock.clone(), ..Config::default() });
        (crate::router(state), clock)
    }

    fn manifest_body(repository: &str, files: Value) -> String {
        json!({
            "version": 1,
            "repository": repository,
            "base": "a".repeat(40),
            "ref": "main",
            "worktree": "b".repeat(64),
            "files": files,
            "skipped": [],
        })
        .to_string()
    }

    fn request(method: &str, path: &str, body: &str, token: Option<&str>) -> axum::http::Request<Body> {
        let mut builder = axum::http::Request::builder().method(method).uri(path);
        if let Some(token) = token {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        builder.header("content-type", "application/json").body(Body::from(body.to_owned())).expect("request")
    }

    #[tokio::test]
    async fn every_route_asks_for_the_token_before_the_body() {
        let app = app();
        for path in ["/daemon/blobs/missing", "/daemon/changes"] {
            for token in [None, Some("wrong")] {
                let resp = app.clone().oneshot(request("POST", path, "not json", token)).await.expect("response");
                assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{path} token {token:?}");
            }
        }
        let resp = app
            .clone()
            .oneshot(request("POST", "/daemon/blobs/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "body", None))
            .await
            .expect("response");
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn a_good_token_reaches_the_handlers() {
        let app = app();
        let body = json!({"hashes": ["a".repeat(64)]}).to_string();
        let resp = app.clone().oneshot(request("POST", "/daemon/blobs/missing", &body, Some("secret"))).await.expect("response");
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn a_bad_hash_is_refused_and_an_oversized_body_is_413() {
        let app = app();
        let bad = json!({"hashes": ["not-a-hash"]}).to_string();
        let resp = app.clone().oneshot(request("POST", "/daemon/blobs/missing", &bad, Some("secret"))).await.expect("response");
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        // A body over 64 KiB is refused as too large before it is parsed.
        let long = format!("{{\"hashes\":[\"{}\"]}}", "a".repeat(MAX_MISSING_JSON));
        let resp = app.clone().oneshot(request("POST", "/daemon/blobs/missing", &long, Some("secret"))).await.expect("response");
        assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE, "a body over the cap is 413");
    }

    #[tokio::test]
    async fn the_daemon_token_has_no_readable_debug() {
        assert_eq!(format!("{:?}", DaemonToken::new("secret".into())), "DaemonToken(..)");
        assert!(DaemonToken::new("secret".into()).verify(b"secret"));
        assert!(!DaemonToken::new("secret".into()).verify(b"secre"));
    }

    #[tokio::test]
    async fn a_change_naming_a_missing_blob_is_422_and_replay_is_idempotent() {
        let (app, _clock) = store_app();
        let hash = "c".repeat(64);
        let body = manifest_body("o/r", json!([{"path": "f", "action": "upsert", "mode": "100644", "sha256": hash}]));
        // The blob isn't stored, so the change is refused.
        let resp = app.clone().oneshot(request("POST", "/daemon/changes", &body, Some("secret"))).await.expect("response");
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY, "a missing blob is 422");

        // Upload the blob, then the change records and replays as the same id.
        let bytes = vec![b'x'; 4];
        let real_hash = hex(&crate::unpushed::sha256(&bytes));
        let put_path = format!("/daemon/blobs/{real_hash}");
        let resp =
            app.clone().oneshot(request("POST", &put_path, &String::from_utf8_lossy(&bytes), Some("secret"))).await.expect("response");
        assert_eq!(resp.status(), StatusCode::OK);

        let body = manifest_body("o/r", json!([{"path": "f", "action": "upsert", "mode": "100644", "sha256": real_hash}]));
        let first = app.clone().oneshot(request("POST", "/daemon/changes", &body, Some("secret"))).await.expect("response");
        assert_eq!(first.status(), StatusCode::OK);
        let first_id = axum::body::to_bytes(first.into_body(), usize::MAX).await.expect("body");
        let again = app.clone().oneshot(request("POST", "/daemon/changes", &body, Some("secret"))).await.expect("response");
        let again_id = axum::body::to_bytes(again.into_body(), usize::MAX).await.expect("body");
        assert_eq!(first_id, again_id, "the same manifest replays as the same id");
    }

    #[tokio::test]
    async fn a_wrong_path_hash_is_400_and_a_mismatched_blob_is_422() {
        let (app, _clock) = store_app();
        let resp = app.clone().oneshot(request("POST", "/daemon/blobs/not-hex", "bytes", Some("secret"))).await.expect("response");
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "a bad path hash is 400");
        let resp = app
            .clone()
            .oneshot(request("POST", &format!("/daemon/blobs/{}", "a".repeat(64)), "bytes", Some("secret")))
            .await
            .expect("response");
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY, "bytes whose SHA-256 isn't the hash are 422");
    }

    #[tokio::test]
    async fn the_daemon_routes_are_rate_limited() {
        let (app, _clock) = store_app();
        let body = json!({"hashes": []}).to_string();
        // The bucket holds a burst of 20 and never refills on a fake clock.
        let mut limited = None;
        for n in 0..=BURST {
            let resp = app.clone().oneshot(request("POST", "/daemon/blobs/missing", &body, Some("secret"))).await.expect("response");
            if resp.status() == StatusCode::TOO_MANY_REQUESTS {
                limited = Some(n);
                break;
            }
        }
        assert!(limited.is_some(), "after the burst, a request is 429");
    }
}

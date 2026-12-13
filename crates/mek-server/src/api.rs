use crate::error::ApiError;
use crate::state::AppState;
use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::{MatchedPath, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use mek_github::{Answer, Signature};
use serde::Serialize;
use tower::ServiceBuilder;
use tower_http::catch_panic::CatchPanicLayer;
use tower_http::compression::CompressionLayer;
use tower_http::request_id::{MakeRequestId, PropagateRequestIdLayer, RequestId, SetRequestIdLayer};
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;

const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");

/// The public router: everything in it answers anyone on the internet, with no secret.
///
/// - `GET /` is a static page that says what mek is
/// - `GET /healthz` says the process is up, and nothing else
/// - `POST /github/webhook` takes what GitHub signed, only when the App's secrets are set
///
/// A route that needs a secret checks it before anything else, and refuses when the secret isn't
/// configured. Metrics and probes go on [`internal_router`]. Anything else is a JSON 404.
pub fn router(state: AppState) -> Router {
    let ids = Ids(state.clone());
    let timeout = state.0.request_timeout;
    let mut app = Router::new().route("/", get(index)).route("/healthz", get(healthz)).fallback(|| async { ApiError::not_found() });
    if state.0.github.is_some() {
        app = app.route("/github/webhook", post(github_webhook));
    }
    app.layer(
        ServiceBuilder::new()
            .layer(SetRequestIdLayer::new(REQUEST_ID, ids))
            .layer(TraceLayer::new_for_http().make_span_with(make_span))
            .layer(PropagateRequestIdLayer::new(REQUEST_ID))
            .layer(middleware::from_fn_with_state(state.clone(), observe))
            .layer(CatchPanicLayer::custom(|_| ApiError::internal("handler panicked").into_response()))
            .layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, timeout))
            .layer(CompressionLayer::new().gzip(true))
            .layer(SetResponseHeaderLayer::if_not_present(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")))
            .layer(SetResponseHeaderLayer::if_not_present(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY")))
            .layer(SetResponseHeaderLayer::if_not_present(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"))),
    )
    .with_state(state)
}

/// The operator's router, for a listener the internet can't reach (`mek serve --internal-addr`):
///
/// - `GET /readyz` runs every probe, the database included; 503 while shutting down
/// - `GET /metrics` Prometheus/OpenMetrics exposition
pub fn internal_router(state: AppState) -> Router {
    Router::new()
        .route("/readyz", get(readyz))
        .route("/metrics", get(metrics))
        .fallback(|| async { ApiError::not_found() })
        .with_state(state)
}

/// The page has no script, style or form, so its policy allows nothing.
async fn index() -> Response {
    let headers = [
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"),
        (header::CACHE_CONTROL, "no-cache"),
    ];
    (headers, Html(include_str!("index.html"))).into_response()
}

#[derive(Clone)]
struct Ids(AppState);

impl MakeRequestId for Ids {
    fn make_request_id<B>(&mut self, _req: &http::Request<B>) -> Option<RequestId> {
        HeaderValue::from_str(&self.0.0.ids.next_id()).ok().map(RequestId::new)
    }
}

/// One span per request, carrying the request id and continuing the caller's trace (`traceparent`)
/// when built with `otel`.
fn make_span(req: &http::Request<axum::body::Body>) -> tracing::Span {
    let request_id = req.headers().get(&REQUEST_ID).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let span = tracing::info_span!("request", method = %req.method(), uri = %req.uri(), version = ?req.version(), request_id);
    mek_telemetry::propagation::extract(&span, req.headers());
    span
}

/// The method as a metrics label. Anyone can send any method name, and each new label is memory
/// kept for good, so the unusual ones share one.
fn method_label(method: &Method) -> &'static str {
    match method.as_str() {
        "GET" => "GET",
        "HEAD" => "HEAD",
        "POST" => "POST",
        "PUT" => "PUT",
        "PATCH" => "PATCH",
        "DELETE" => "DELETE",
        "OPTIONS" => "OPTIONS",
        _ => "other",
    }
}

/// Counts and times each request, by matched route, never by raw path.
async fn observe(State(s): State<AppState>, matched: Option<MatchedPath>, req: Request, next: Next) -> Response {
    let method = method_label(req.method());
    let route = matched.map_or_else(|| "(unmatched)".to_string(), |m| m.as_str().to_string());
    let start = s.0.clock.now();
    s.0.metrics.http_in_flight.inc();
    let resp = next.run(req).await;
    s.0.metrics.http_in_flight.dec();
    let elapsed = s.0.clock.now().saturating_duration_since(start);
    s.0.metrics.observe_http(method, &route, resp.status().as_u16(), elapsed);
    resp
}

/// Body of `/healthz`.
#[derive(Serialize)]
struct HealthStatus {
    /// Always `ok`: a process that can't say so doesn't answer.
    status: &'static str,
}

/// The process is up and answering. It asks nothing else, on purpose: Fly calls this every few
/// seconds, and a query would keep Neon's compute from ever suspending.
async fn healthz() -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(HealthStatus { status: "ok" })).into_response()
}

/// Body of `/github/webhook`'s good answers.
#[derive(Serialize)]
struct DeliveryStatus {
    /// `queued` or `ignored`.
    status: &'static str,
}

/// A delivery from GitHub, or from someone who says so. The body is read only if there is a signature,
/// and parsed only if it is right. The work is done later: GitHub waits ten seconds for an answer.
async fn github_webhook(State(s): State<AppState>, headers: HeaderMap, body: Body) -> Response {
    let refuse = |status, code, message: &str| ApiError::new(status, code, message).into_response();
    let unsigned = || refuse(StatusCode::UNAUTHORIZED, "unsigned", "the signature is missing or wrong");
    let busy = || refuse(StatusCode::SERVICE_UNAVAILABLE, "busy", "try again later");
    let header = |name| headers.get(name).map(HeaderValue::as_bytes);
    let Some(receiver) = &s.0.github else { return ApiError::not_found().into_response() };
    let Some(signature) = header("x-hub-signature-256").and_then(Signature::parse) else { return unsigned() };
    let Ok(_reading) = s.0.webhook_bodies.try_acquire() else { return busy() };
    let Ok(body) = axum::body::to_bytes(body, mek_github::MAX_DELIVERY).await else {
        return refuse(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "the body is over 1 MiB, or was cut short");
    };
    match receiver.receive(&signature, header("x-github-event"), &body) {
        Answer::Queued => (StatusCode::ACCEPTED, Json(DeliveryStatus { status: "queued" })).into_response(),
        Answer::Ignored => Json(DeliveryStatus { status: "ignored" }).into_response(),
        Answer::Unsigned => unsigned(),
        Answer::Malformed => refuse(StatusCode::BAD_REQUEST, "malformed", "not the event it says it is"),
        Answer::Busy => busy(),
    }
}

/// Body of `/readyz`.
#[derive(Serialize)]
struct ReadyStatus {
    /// `ok`, `unhealthy` or `shutting_down`.
    status: &'static str,
    probes: Vec<crate::ProbeResult>,
}

async fn readyz(State(s): State<AppState>) -> Response {
    if s.is_shutting_down() {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(ReadyStatus { status: "shutting_down", probes: Vec::new() })).into_response();
    }
    let probes = s.probe_all().await;
    if probes.iter().all(|p| p.healthy) {
        Json(ReadyStatus { status: "ok", probes }).into_response()
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, Json(ReadyStatus { status: "unhealthy", probes })).into_response()
    }
}

async fn metrics(State(s): State<AppState>) -> Response {
    ([(header::CONTENT_TYPE, mek_telemetry::metrics::CONTENT_TYPE)], s.metrics().render()).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, Probe, ProbeFuture};
    use axum::body::Body;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tower::ServiceExt as _;

    /// A dependency that is down, counting how often it is asked.
    #[derive(Default)]
    struct Down(AtomicUsize);

    impl Probe for Down {
        fn name(&self) -> &'static str {
            "database"
        }
        fn check(&self) -> ProbeFuture<'_> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(std::future::ready(Err("down".to_string())))
        }
    }

    async fn status(app: Router, method: &str, path: &str) -> StatusCode {
        let req = Request::builder().method(method).uri(path).body(Body::empty()).expect("request");
        app.oneshot(req).await.expect("response").status()
    }

    /// The health check leaves the database alone; only `/readyz`, on the internal listener, asks.
    #[tokio::test]
    async fn healthz_never_asks_a_dependency() {
        let down = Arc::new(Down::default());
        let state = AppState::new(Config { probes: vec![down.clone()], ..Config::default() });
        for _ in 0..3 {
            assert_eq!(status(router(state.clone()), "GET", "/healthz").await, StatusCode::OK);
        }
        assert_eq!(down.0.load(Ordering::SeqCst), 0);
        assert_eq!(status(internal_router(state), "GET", "/readyz").await, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(down.0.load(Ordering::SeqCst), 1);
    }

    /// A stranger can't grow the metrics: made-up methods and paths share one label each.
    #[tokio::test]
    async fn unknown_methods_and_paths_share_a_metrics_label() {
        let state = AppState::new(Config::default());
        for (method, path) in [("AAA", "/healthz"), ("BBB", "/healthz"), ("GET", "/x1"), ("GET", "/x2")] {
            status(router(state.clone()), method, path).await;
        }
        let text = state.metrics().render();
        assert!(text.contains(r#"mek_http_requests_total{method="other",route="/healthz",status="405"} 2"#), "{text}");
        assert!(text.contains(r#"mek_http_requests_total{method="GET",route="(unmatched)",status="404"} 2"#), "{text}");
        for made_up in ["AAA", "BBB", "/x1", "/x2"] {
            assert!(!text.contains(made_up), "{made_up}: {text}");
        }
    }
}

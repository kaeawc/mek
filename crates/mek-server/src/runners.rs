//! The route a runner on someone's own computer asks for work on (`mek_machines::runner`, #231):
//! `POST /runner/claim`, a long poll. On the public router, because a runner is anywhere and mek never
//! reaches into its network. Off unless `MEK_RUNNER_SECRET` and `MEK_RUNNERS` are set.
//!
//! The runner's token (`Bearer <name>:<hmac>`) is checked in constant time before a byte of the body
//! is read; an unknown runner and a wrong token are refused alike. Once it has a job, the runner's
//! `mek job` uses the job's own routes (`machine_jobs`) with the job's token.

use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
pub use mek_machines::runner::Runners;
use mek_machines::runner::{Claim, LONG_POLL, MAX_RUNNING};
use serde_json::json;

use crate::state::AppState;

/// The largest claim body: [`MAX_RUNNING`] ids and change.
const MAX_CLAIM: usize = 16 << 10;

/// What a held claim leaves of the router's request timeout, so the claim answers before the timeout does.
const MARGIN: Duration = Duration::from_secs(2);

fn refused() -> Response {
    (StatusCode::NOT_FOUND, Json(json!({"error": "not_found"}))).into_response()
}

/// How long a claim may be held under a router whose requests time out after `timeout`.
pub(crate) fn hold(timeout: Duration) -> Duration {
    timeout.saturating_sub(MARGIN).min(LONG_POLL)
}

/// `POST /runner/claim`: the runner says how many jobs it can start and which it runs; mek answers with a
/// job to start, when one is waiting or comes within the poll, and the jobs to stop.
pub(crate) async fn claim(State(state): State<AppState>, headers: HeaderMap, body: Body) -> Response {
    let Some(runners) = state.0.runners.as_ref() else { return refused() };
    let presented = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
    let Some(name) = presented.and_then(|p| runners.authenticate(p)) else { return refused() };
    let Ok(bytes) = axum::body::to_bytes(body, MAX_CLAIM).await else {
        return (StatusCode::PAYLOAD_TOO_LARGE, Json(json!({"error": "too_large"}))).into_response();
    };
    let Ok(claim) = serde_json::from_slice::<Claim>(&bytes) else {
        return (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({"error": "malformed"}))).into_response();
    };
    if claim.running.len() > MAX_RUNNING {
        return (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({"error": "too_many_running"}))).into_response();
    }
    let runners: &Arc<Runners> = runners;
    Json(runners.claim(&name, &claim, hold(state.0.request_timeout)).await).into_response()
}

#[cfg(test)]
mod tests {
    use axum::http::Request;
    use mek_core::clock::Fake;
    use mek_machines::provider::{Job, Provider};
    use mek_machines::runner::{Claimed, RunnerProvider, token};
    use mek_machines::{MachineId, Size};
    use tower::ServiceExt as _;

    use super::*;
    use crate::state::Config;

    fn world() -> (Arc<Runners>, axum::Router) {
        let clock = Arc::new(Fake::at_unix(1_766_000_000));
        let runners = Arc::new(Runners::new(b"secret".to_vec(), vec![("mac".to_owned(), "acme".to_owned())], clock.clone()));
        let app = crate::api::router(AppState::new(Config {
            runners: Some(runners.clone()),
            clock,
            request_timeout: MARGIN,
            ..Config::default()
        }));
        (runners, app)
    }

    fn req(auth: Option<&str>, body: &str) -> Request<Body> {
        let mut r = Request::builder().method("POST").uri("/runner/claim");
        if let Some(a) = auth {
            r = r.header(header::AUTHORIZATION, format!("Bearer {a}"));
        }
        r.body(Body::from(body.to_owned())).expect("request")
    }

    #[test]
    fn a_claim_is_held_short_of_the_routers_timeout() {
        assert_eq!(hold(Duration::from_secs(10)), Duration::from_secs(8));
        assert_eq!(hold(Duration::from_secs(600)), LONG_POLL);
        assert_eq!(hold(Duration::from_secs(1)), Duration::ZERO);
    }

    #[tokio::test]
    async fn a_runner_claims_a_queued_job() {
        let (runners, app) = world();
        let auth = format!("mac:{}", token(b"secret", "mac"));
        // Seen first, so the tenant's provider takes jobs.
        let r = app.clone().oneshot(req(Some(&auth), r#"{"free":0}"#)).await.expect("claim");
        assert_eq!(r.status(), StatusCode::OK);
        let provider = RunnerProvider::new(runners, "acme");
        let job = Job { id: "j1".to_owned(), size: Size::OWN, time_limit: Duration::from_secs(60), env: vec![], pool: None };
        assert_eq!(provider.start(&job).await.expect("queued"), MachineId("j1".to_owned()));
        let r = app.oneshot(req(Some(&auth), r#"{"free":1,"running":[]}"#)).await.expect("claim");
        assert_eq!(r.status(), StatusCode::OK);
        let body = axum::body::to_bytes(r.into_body(), 1 << 20).await.expect("body");
        let claimed: Claimed = serde_json::from_slice(&body).expect("json");
        assert_eq!(claimed.job.map(|a| a.id).as_deref(), Some("j1"));
    }

    #[tokio::test]
    async fn strangers_and_bad_bodies_are_refused() {
        let (_, app) = world();
        let job_token = mek_machines::job::token(b"secret", "mac");
        for auth in
            [None, Some("mac"), Some("mac:nope"), Some(&*format!("mac:{job_token}")), Some(&*format!("pc:{}", token(b"secret", "pc")))]
        {
            let r = app.clone().oneshot(req(auth, r#"{"free":1}"#)).await.expect("call");
            assert_eq!(r.status(), StatusCode::NOT_FOUND, "{auth:?}");
        }
        let auth = format!("mac:{}", token(b"secret", "mac"));
        let r = app.clone().oneshot(req(Some(&auth), "{")).await.expect("call");
        assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let many: Vec<String> = (0..=MAX_RUNNING).map(|i| format!("j{i}")).collect();
        let body = serde_json::to_string(&json!({"free": 0, "running": many})).expect("json");
        let r = app.oneshot(req(Some(&auth), &body)).await.expect("call");
        assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn without_runners_the_route_is_not_there() {
        let app = crate::api::router(AppState::new(Config::default()));
        let r = app.oneshot(req(Some("mac:x"), "{}")).await.expect("call");
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }
}

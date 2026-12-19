//! The routes a machine's `mek job` talks to (`mek_machines::job`): its spec, its log in pieces and its
//! report. On the public router, because a machine is anywhere: a Fly app of a tenant's, or a runner on
//! someone's own computer (#231). Off unless `MEK_MACHINE_SECRET` is set.
//!
//! Each route checks the job's token (an HMAC of its id) in constant time before it reads a byte of
//! the body, and refuses an unknown job the same way as a wrong token, so a stranger learns nothing.
//!
//! The board is in memory: a job whose mek restarts is lost, its booking stays open until the sweep
//! stops its machine, and the job is asked for again. A run's jobs are short (an hour at most), so
//! this costs one job's time, not a run's correctness.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use mek_core::clock::lock;
use mek_machines::job::{self, MAX_LOG, MAX_PIECE, Report, Spec};
use serde_json::json;
use tokio::sync::watch;

use crate::state::AppState;

/// The largest report body.
const MAX_REPORT: usize = 16 << 10;

/// Jobs waiting for a machine or running on one.
pub struct Board {
    secret: Vec<u8>,
    jobs: Mutex<HashMap<String, Entry>>,
}

struct Entry {
    spec: Spec,
    log: Vec<u8>,
    dropped: usize,
    report: watch::Sender<Option<Report>>,
}

impl std::fmt::Debug for Board {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Board").field("jobs", &lock(&self.jobs).len()).finish_non_exhaustive()
    }
}

/// A posted job: its token for the machine, and its report when it comes.
pub struct Posted {
    /// The token to start the machine with, as `MEK_JOB_TOKEN`.
    pub token: String,
    report: watch::Receiver<Option<Report>>,
}

impl Posted {
    /// The report, or `None` when `limit` passes first or the job is forgotten.
    pub async fn report(mut self, limit: Duration) -> Option<Report> {
        let wait = self.report.wait_for(Option::is_some);
        match tokio::time::timeout(limit, wait).await {
            Ok(Ok(r)) => r.clone(),
            _ => None,
        }
    }
}

impl Board {
    /// A board whose tokens are HMACs under `secret`.
    pub fn new(secret: Vec<u8>) -> Self {
        Board { secret, jobs: Mutex::default() }
    }

    /// Posts `spec` for a machine to take, replacing a job with the same id.
    pub fn post(&self, spec: Spec) -> Posted {
        let token = job::token(&self.secret, &spec.id);
        let (tx, rx) = watch::channel(None);
        lock(&self.jobs).insert(spec.id.clone(), Entry { spec, log: Vec::new(), dropped: 0, report: tx });
        Posted { token, report: rx }
    }

    /// Job `id`'s log so far, and how many bytes past [`MAX_LOG`] were dropped.
    pub fn log(&self, id: &str) -> Option<(Vec<u8>, usize)> {
        lock(&self.jobs).get(id).map(|e| (e.log.clone(), e.dropped))
    }

    /// Forgets job `id`: its machine's later calls are refused.
    pub fn forget(&self, id: &str) {
        lock(&self.jobs).remove(id);
    }

    fn known(&self, id: &str, headers: &HeaderMap) -> bool {
        let presented = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
        let Some(presented) = presented else { return false };
        // The token first, in constant time; then whether the job is here. Both refuse alike.
        job::verify(&self.secret, id, presented) && lock(&self.jobs).contains_key(id)
    }
}

fn refused() -> Response {
    (StatusCode::NOT_FOUND, Json(json!({"error": "not_found"}))).into_response()
}

fn board(state: &AppState) -> Option<&Arc<Board>> {
    state.0.machine_jobs.as_ref()
}

/// `GET /machine/jobs/{id}`: the spec.
pub(crate) async fn spec(State(state): State<AppState>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let Some(board) = board(&state) else { return refused() };
    if !board.known(&id, &headers) {
        return refused();
    }
    match lock(&board.jobs).get(&id) {
        Some(e) => Json(e.spec.clone()).into_response(),
        None => refused(),
    }
}

/// `POST /machine/jobs/{id}/log`: the next piece of the log, at most [`MAX_PIECE`] bytes.
pub(crate) async fn log(State(state): State<AppState>, Path(id): Path<String>, headers: HeaderMap, body: Body) -> Response {
    let Some(board) = board(&state) else { return refused() };
    if !board.known(&id, &headers) {
        return refused();
    }
    let Ok(bytes) = axum::body::to_bytes(body, MAX_PIECE).await else {
        return (StatusCode::PAYLOAD_TOO_LARGE, Json(json!({"error": "too_large"}))).into_response();
    };
    let mut jobs = lock(&board.jobs);
    let Some(e) = jobs.get_mut(&id) else { return refused() };
    let room = MAX_LOG.saturating_sub(e.log.len());
    let take = room.min(bytes.len());
    e.log.extend_from_slice(&bytes[..take]);
    e.dropped = e.dropped.saturating_add(bytes.len().saturating_sub(take));
    StatusCode::NO_CONTENT.into_response()
}

/// `POST /machine/jobs/{id}/report`: the job's end. A second report changes nothing.
pub(crate) async fn report(State(state): State<AppState>, Path(id): Path<String>, headers: HeaderMap, body: Body) -> Response {
    let Some(board) = board(&state) else { return refused() };
    if !board.known(&id, &headers) {
        return refused();
    }
    let Ok(bytes) = axum::body::to_bytes(body, MAX_REPORT).await else {
        return (StatusCode::PAYLOAD_TOO_LARGE, Json(json!({"error": "too_large"}))).into_response();
    };
    let Ok(report) = serde_json::from_slice::<Report>(&bytes) else {
        return (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({"error": "malformed"}))).into_response();
    };
    let jobs = lock(&board.jobs);
    let Some(e) = jobs.get(&id) else { return refused() };
    e.report.send_if_modified(|r| {
        if r.is_some() {
            return false;
        }
        *r = Some(report);
        true
    });
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use axum::http::Request;
    use mek_machines::job::{Ending, Phases, Source};
    use tower::ServiceExt;

    use super::*;
    use crate::state::Config;

    fn spec(id: &str) -> Spec {
        Spec {
            id: id.to_owned(),
            function: "test".to_owned(),
            source: Source::Tarball { url: "https://example.invalid/t".to_owned(), token: "t".to_owned(), commit: "abc".to_owned() },
            workspace: String::new(),
            prepare: vec![],
            argv: vec!["true".to_owned()],
            env: BTreeMap::new(),
            time_limit_secs: 60,
        }
    }

    fn app(board: Arc<Board>) -> axum::Router {
        crate::api::router(AppState::new(Config { machine_jobs: Some(board), ..Config::default() }))
    }

    fn req(method: &str, uri: &str, token: Option<&str>, body: impl Into<Body>) -> Request<Body> {
        let mut r = Request::builder().method(method).uri(uri);
        if let Some(t) = token {
            r = r.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        r.body(body.into()).expect("request")
    }

    #[tokio::test]
    async fn a_machine_reads_its_spec_sends_its_log_and_reports_once() {
        let board = Arc::new(Board::new(b"secret".to_vec()));
        let posted = board.post(spec("aaaaaaa1"));
        let token = posted.token.clone();
        let app = app(board.clone());

        let r = app.clone().oneshot(req("GET", "/machine/jobs/aaaaaaa1", Some(&token), Body::empty())).await.expect("spec");
        assert_eq!(r.status(), StatusCode::OK);
        let body = axum::body::to_bytes(r.into_body(), 1 << 20).await.expect("body");
        assert_eq!(serde_json::from_slice::<Spec>(&body).expect("spec"), spec("aaaaaaa1"));

        for piece in ["compiling\n", "ok\n"] {
            let r = app.clone().oneshot(req("POST", "/machine/jobs/aaaaaaa1/log", Some(&token), piece)).await.expect("log");
            assert_eq!(r.status(), StatusCode::NO_CONTENT);
        }
        assert_eq!(board.log("aaaaaaa1"), Some((b"compiling\nok\n".to_vec(), 0)));

        let report = Report { ending: Ending::Passed, exit: Some(0), summary: "12 tests".to_owned(), phases: Phases::default() };
        let later = Report { ending: Ending::Failed, ..report.clone() };
        for r in [&report, &later] {
            let body = serde_json::to_vec(r).expect("json");
            let r = app.clone().oneshot(req("POST", "/machine/jobs/aaaaaaa1/report", Some(&token), body)).await.expect("report");
            assert_eq!(r.status(), StatusCode::NO_CONTENT);
        }
        assert_eq!(posted.report(Duration::from_secs(1)).await, Some(report));
    }

    #[tokio::test]
    async fn a_wrong_token_another_jobs_token_and_an_unknown_job_are_refused_alike() {
        let board = Arc::new(Board::new(b"secret".to_vec()));
        let a = board.post(spec("aaaaaaa1"));
        let b = board.post(spec("aaaaaaa2"));
        let app = app(board.clone());
        let stranger = job::token(b"secret", "aaaaaaa3");
        for (uri, token) in [
            ("/machine/jobs/aaaaaaa1", None),
            ("/machine/jobs/aaaaaaa1", Some("nope")),
            ("/machine/jobs/aaaaaaa1", Some(b.token.as_str())),
            ("/machine/jobs/aaaaaaa3", Some(stranger.as_str())),
        ] {
            let r = app.clone().oneshot(req("GET", uri, token, Body::empty())).await.expect("call");
            assert_eq!(r.status(), StatusCode::NOT_FOUND, "{uri} {token:?}");
        }
        board.forget("aaaaaaa1");
        let r = app.clone().oneshot(req("GET", "/machine/jobs/aaaaaaa1", Some(&a.token), Body::empty())).await.expect("call");
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        assert_eq!(a.report(Duration::from_millis(10)).await, None);
    }

    #[tokio::test]
    async fn a_long_log_keeps_its_first_bytes_and_counts_the_rest() {
        let board = Arc::new(Board::new(b"secret".to_vec()));
        let posted = board.post(spec("aaaaaaa1"));
        let app = app(board.clone());
        let piece = vec![b'x'; MAX_PIECE];
        let pieces = MAX_LOG / MAX_PIECE + 1;
        for _ in 0..pieces {
            let r = app.clone().oneshot(req("POST", "/machine/jobs/aaaaaaa1/log", Some(&posted.token), piece.clone())).await.expect("log");
            assert_eq!(r.status(), StatusCode::NO_CONTENT);
        }
        let (log, dropped) = board.log("aaaaaaa1").expect("log");
        assert_eq!((log.len(), dropped), (MAX_LOG, MAX_PIECE));
        let too_big = vec![b'x'; MAX_PIECE + 1];
        let r = app.oneshot(req("POST", "/machine/jobs/aaaaaaa1/log", Some(&posted.token), too_big)).await.expect("log");
        assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn without_a_secret_the_routes_are_not_there() {
        let app = crate::api::router(AppState::new(Config::default()));
        let r = app.oneshot(req("GET", "/machine/jobs/aaaaaaa1", Some("x"), Body::empty())).await.expect("call");
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }
}

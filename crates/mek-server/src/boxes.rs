//! Box runs (#277, #278, #279): `POST /api/v1/box/runs` starts a developer's command on their repository's box over
//! their working tree, and `GET /api/v1/box/runs/{id}/log` follows its log to its end. Both take the daemon's bearer
//! token (`MEK_DAEMON_TOKEN`), so only the owner runs a box until per-developer sign-in (#284).
//!
//! A run's request carries the daemon's change manifest: its blobs are uploaded first through the daemon's routes,
//! which scan them with erk, and the manifest is scanned and recorded here as `POST /daemon/changes` does, so its
//! blobs are kept while the run reads them. The machine fetches each blob it writes from
//! `GET /machine/jobs/{id}/blobs/{hash}` with its job's token (`machine_jobs`).
//!
//! What is followed is in memory: a run's log on the [`Board`] while its machine runs, then its end, kept for
//! [`KEEP`] after it. A mek that restarts loses its runs' logs; the machine's booking and the sweep are as for any
//! job.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use mek_core::clock::lock;
use mek_github::boxes::{Boxes, Refused, Request};
use mek_machines::Size;
use mek_machines::board::Board;
use mek_machines::job::OverlayFile;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::daemon::{authorize, content_length, malformed, rate_limited, too_large};
use crate::error::ApiError;
use crate::state::AppState;
use crate::unpushed::{Action, MAX_FILES};

/// The largest run request: the manifest's 1 MiB and the command's 64 KiB.
const MAX_REQUEST: usize = 1 << 21;

/// The most of a log one answer carries.
const MAX_ANSWER: usize = 256 << 10;

/// The longest a log request waits for more, under the server's request timeout (10 s by default).
const MAX_WAIT: Duration = Duration::from_secs(8);

/// How long a run's end is kept for its follower after it.
pub const KEEP: Duration = Duration::from_hours(1);

/// The most runs kept at once; past it, the oldest that has ended is forgotten.
const MAX_RUNS: usize = 64;

/// The box runs of this mek: what starts them, the board their logs are on, and the runs being followed.
pub struct BoxApi {
    boxes: Arc<Boxes>,
    board: Arc<Board>,
    runs: Mutex<HashMap<String, Arc<Run>>>,
}

impl BoxApi {
    #[must_use]
    pub fn new(boxes: Boxes, board: Arc<Board>) -> Self {
        BoxApi { boxes: Arc::new(boxes), board, runs: Mutex::default() }
    }
}

/// One run: its job on the board, and its end once it has come.
struct Run {
    job: String,
    ended: watch::Sender<Option<Arc<Ended>>>,
    started: Duration,
}

/// How a run ended, as its follower is told.
#[derive(Debug, PartialEq, Eq)]
struct Ended {
    log: Vec<u8>,
    /// `passed`, `failed`, `timed_out`, `broken`, or `none` when the machine sent no report.
    ending: String,
    exit: Option<i32>,
    summary: String,
    cents: u64,
    /// Where the time went, in milliseconds: mek's start and settle, and the machine's phases.
    timing: Value,
}

/// The body of `POST /api/v1/box/runs`.
#[derive(Deserialize)]
struct Start {
    /// The daemon's change manifest, as `POST /daemon/changes` takes it.
    manifest: Value,
    argv: Vec<String>,
    /// A box size's name ([`Size::BOXES`]); `16x` when left out.
    #[serde(default)]
    size: Option<String>,
    #[serde(default)]
    limit_secs: Option<u64>,
}

fn api(state: &AppState) -> Option<&Arc<BoxApi>> {
    state.0.boxes.as_ref()
}

/// `POST /api/v1/box/runs`: starts a run and answers its id, `202`.
pub(crate) async fn start(State(state): State<AppState>, headers: HeaderMap, body: Body) -> Response {
    let Some(api) = api(&state) else { return ApiError::not_found().into_response() };
    let daemon = match authorize(&state, &headers) {
        Ok(daemon) => daemon,
        Err(response) => return response,
    };
    if !daemon.limiter.allow() {
        return rate_limited();
    }
    if content_length(&headers).is_some_and(|length| length > MAX_REQUEST) {
        return too_large("the run request");
    }
    let Ok(bytes) = axum::body::to_bytes(body, MAX_REQUEST).await else { return too_large("the run request") };
    let Ok(start) = serde_json::from_slice::<Start>(&bytes) else {
        return malformed("the body isn't {\"manifest\": {...}, \"argv\": [...], \"size\"?, \"limit_secs\"?}");
    };
    let size = match box_size(start.size.as_deref()) {
        Ok(size) => size,
        Err(response) => return response,
    };
    let Ok(manifest_bytes) = serde_json::to_vec(&start.manifest) else { return malformed("the manifest isn't JSON") };
    // Before the store is asked anything: a repository with no box records nothing.
    let repository = start.manifest.get("repository").and_then(Value::as_str).unwrap_or_default().to_owned();
    if !api.boxes.has(&repository) {
        return ApiError::new(StatusCode::NOT_FOUND, "no_box", format!("{repository} has no box on this mek")).into_response();
    }
    let (manifest, _change) = match crate::daemon::record(&state, daemon, &manifest_bytes).await {
        Ok(recorded) => recorded,
        Err(response) => return response,
    };
    if manifest.files.len() > MAX_FILES {
        return malformed(format!("at most {MAX_FILES} files"));
    }
    let overlay = manifest
        .files
        .iter()
        .map(|f| match f.action {
            Action::Upsert => OverlayFile { path: f.path.clone(), sha256: f.sha256.clone(), mode: f.mode.map(str::to_owned) },
            Action::Delete => OverlayFile { path: f.path.clone(), sha256: None, mode: None },
        })
        .collect();
    let run = state.0.ids.next_id();
    let request = Request {
        repository: manifest.repository.clone(),
        base: manifest.base.clone(),
        overlay,
        argv: start.argv,
        size,
        limit_secs: start.limit_secs.unwrap_or(mek_github::boxes::DEFAULT_LIMIT_SECS),
        run: run.clone(),
    };
    let started = match api.boxes.start(request).await {
        Ok(started) => started,
        Err(Refused::NoBox(repository)) => {
            return ApiError::new(StatusCode::NOT_FOUND, "no_box", format!("{repository} has no box on this mek")).into_response();
        }
        Err(Refused::Invalid(why)) => return malformed(why),
        Err(e @ Refused::Github(..)) => {
            tracing::warn!(error = %e, "a box run got no token from GitHub");
            return ApiError::new(StatusCode::BAD_GATEWAY, "github", e.to_string()).into_response();
        }
    };
    let (ended, _) = watch::channel(None);
    let entry = Arc::new(Run { job: started.job.clone(), ended, started: state.0.clock.unix() });
    keep(api, &run, entry.clone(), state.0.clock.unix());
    let job = started.job;
    tracing::info!(run, job, repository = manifest.repository, "box run started");
    tokio::spawn(follow(entry, started.running));
    (StatusCode::ACCEPTED, Json(json!({"run": run, "job": job}))).into_response()
}

/// The box size `name` names, `16x` when there is none, or the answer for one there isn't.
fn box_size(name: Option<&str>) -> Result<Size, Response> {
    let name = name.unwrap_or("16x");
    Size::of_box(name).ok_or_else(|| {
        let names: Vec<&str> = Size::BOXES.iter().map(|(n, _)| *n).collect();
        malformed(format!("no box size {name:?}: one of {}", names.join(", ")))
    })
}

/// Waits for `running` to end and keeps its end on `run` for the follower.
async fn follow(run: Arc<Run>, running: mek_github::Running) {
    let ended = match running.await {
        Ok(done) => {
            let (ending, exit, summary, phases) = match &done.report {
                Some(r) => (format!("{:?}", r.ending), r.exit, r.summary.clone(), serde_json::to_value(r.phases).unwrap_or_default()),
                None => ("none".to_owned(), None, "the machine sent no report before its limit".to_owned(), Value::Null),
            };
            let timing = json!({
                "start_ms": done.timing.start_ms,
                "start_steps": done.timing.start_steps,
                "report_ms": done.timing.report_ms,
                "settle_ms": done.timing.settle_ms,
                "phases": phases,
            });
            Ended { log: done.log, ending: snake(&ending), exit, summary, cents: done.cost.0, timing }
        }
        Err(why) => Ended {
            log: Vec::new(),
            ending: "broken".to_owned(),
            exit: None,
            summary: format!("no machine: {why}"),
            cents: 0,
            timing: Value::Null,
        },
    };
    run.ended.send_replace(Some(Arc::new(ended)));
}

/// `Passed` as `passed`, `TimedOut` as `timed_out`: the report's own names.
fn snake(debug: &str) -> String {
    let mut out = String::new();
    for (i, c) in debug.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// Keeps `run`, forgetting runs that ended more than [`KEEP`] ago, and the oldest ended one past [`MAX_RUNS`].
fn keep(api: &BoxApi, id: &str, run: Arc<Run>, now: Duration) {
    let mut runs = lock(&api.runs);
    runs.retain(|_, r| r.ended.borrow().is_none() || now.saturating_sub(r.started) < KEEP);
    if runs.len() >= MAX_RUNS
        && let Some(oldest) = runs.iter().filter(|(_, r)| r.ended.borrow().is_some()).min_by_key(|(_, r)| r.started).map(|(k, _)| k.clone())
    {
        runs.remove(&oldest);
    }
    runs.insert(id.to_owned(), run);
}

/// `from=N` of `GET /api/v1/box/runs/{id}/log`'s query: the byte the answer starts at, the last answer's `next`; 0
/// without one. `None` for a `from` that isn't a number.
fn from_query(query: Option<&str>) -> Option<usize> {
    let found = query.unwrap_or_default().split('&').find_map(|pair| pair.strip_prefix("from="));
    found.map_or(Some(0), |n| n.parse().ok())
}

/// `GET /api/v1/box/runs/{id}/log?from=N`: the log from byte `N`, as soon as there is any, or empty after
/// [`MAX_WAIT`]. `done` with the run's end once every byte has been read.
pub(crate) async fn log(State(state): State<AppState>, Path(id): Path<String>, RawQuery(query): RawQuery, headers: HeaderMap) -> Response {
    let Some(api) = api(&state) else { return ApiError::not_found().into_response() };
    if let Err(response) = authorize(&state, &headers) {
        return response;
    }
    let Some(from) = from_query(query.as_deref()) else { return malformed("from isn't a byte offset") };
    let Some(run) = lock(&api.runs).get(&id).cloned() else {
        return ApiError::new(StatusCode::NOT_FOUND, "no_run", "no such run, or it ended over an hour ago").into_response();
    };
    let mut ended = run.ended.subscribe();
    let deadline = tokio::time::Instant::now() + MAX_WAIT;
    loop {
        // Made before the look: a piece or an end between the look and the wait still wakes it.
        let changed = api.board.changes().notified();
        if let Some(end) = ended.borrow_and_update().clone() {
            return answer_ended(&end, from);
        }
        if let Some((piece, _)) = api.board.log_from(&run.job, from, MAX_ANSWER)
            && !piece.is_empty()
        {
            return answer(&piece, from, None);
        }
        tokio::select! {
            () = changed => {}
            _ = ended.changed() => {}
            () = tokio::time::sleep_until(deadline) => return answer(&[], from, None),
        }
    }
}

fn answer_ended(end: &Ended, from: usize) -> Response {
    let to = end.log.len().min(from.saturating_add(MAX_ANSWER));
    let piece = end.log.get(from..to).unwrap_or_default();
    let done = to >= end.log.len();
    answer(piece, from, done.then_some(end))
}

fn answer(piece: &[u8], from: usize, end: Option<&Ended>) -> Response {
    let mut body = json!({
        "data": base64::engine::general_purpose::STANDARD.encode(piece),
        "next": from.saturating_add(piece.len()),
        "done": end.is_some(),
    });
    if let Some(end) = end {
        body["ending"] = json!(end.ending);
        body["exit"] = json!(end.exit);
        body["summary"] = json!(end.summary);
        body["cents"] = json!(end.cents);
        body["timing"] = end.timing.clone();
    }
    Json(body).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_offset_is_read_from_the_query() {
        assert_eq!(from_query(None), Some(0));
        assert_eq!(from_query(Some("from=42")), Some(42));
        assert_eq!(from_query(Some("x=1&from=7")), Some(7));
        assert_eq!(from_query(Some("from=-1")), None);
    }

    #[test]
    fn an_ending_reads_as_the_reports_own_name() {
        assert_eq!(snake("Passed"), "passed");
        assert_eq!(snake("TimedOut"), "timed_out");
    }

    #[test]
    fn an_ended_run_is_answered_in_pieces_then_done() {
        let end = Ended {
            log: vec![b'x'; MAX_ANSWER + 10],
            ending: "passed".to_owned(),
            exit: Some(0),
            summary: "box passed".to_owned(),
            cents: 3,
            timing: Value::Null,
        };
        let first = answer_ended(&end, 0);
        assert_eq!(first.status(), StatusCode::OK);
        let read = |r: Response| async move {
            let bytes = axum::body::to_bytes(r.into_body(), usize::MAX).await.expect("body");
            serde_json::from_slice::<Value>(&bytes).expect("JSON")
        };
        let rt = tokio::runtime::Builder::new_current_thread().build().expect("runtime");
        let first = rt.block_on(read(first));
        assert_eq!((first["next"].as_u64(), first["done"].as_bool()), (Some(MAX_ANSWER as u64), Some(false)));
        let second = rt.block_on(read(answer_ended(&end, MAX_ANSWER)));
        assert_eq!(
            (second["next"].as_u64(), second["done"].as_bool(), second["exit"].as_i64()),
            (Some(MAX_ANSWER as u64 + 10), Some(true), Some(0))
        );
    }
}

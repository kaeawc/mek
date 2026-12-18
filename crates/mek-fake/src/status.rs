//! Activity as status records, after the Program Status Protocol (OSC 7501, revision 0.4), the
//! model of activity mek adopts. Every [`Event`] maps to exactly one record ([`Event::status`]),
//! with its ground truth beside it ([`Event::report`]). A [`Board`] keeps the latest record per
//! path: each report replaces its record whole, and `clear` removes a path and everything beneath.

use crate::event::{Basis, CauseKind, Event, EventKind, Outcome, Scope, Terminal, Truth, Verdict, Wait};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt::Write as _;

pub const MAX_SEGMENTS: usize = 8;
pub const MAX_SEGMENT: usize = 32;
pub const MAX_ID: usize = 128;
pub const MAX_TITLE: usize = 192;
pub const MAX_MSG: usize = 2048;

/// What a program is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Idle,
    Working,
    Blocked,
    Done,
    Error,
    /// Removes the path and everything beneath it.
    Clear,
}

/// What a blocked program waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BlockKind {
    Permission,
    Question,
    Auth,
}

/// Why a record breaks the protocol's rules.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum StatusError {
    #[error("an id has 1 to {MAX_SEGMENTS} segments and at most {MAX_ID} bytes")]
    IdLength,
    #[error("a segment is 1 to {MAX_SEGMENT} of A-Z a-z 0-9 _ . + -")]
    Segment,
    #[error("progress is 0 to 100")]
    Progress,
    #[error("a kind goes only with blocked")]
    Kind,
    #[error("a title is plain text of at most {MAX_TITLE} bytes")]
    Title,
    #[error("a message is plain text of at most {MAX_MSG} bytes")]
    Msg,
}

fn segment_ok(s: &str) -> bool {
    (1..=MAX_SEGMENT).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-'))
}

/// A record's path: `a/b/c`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct StatusId(String);

impl StatusId {
    pub fn parse(id: &str) -> Result<StatusId, StatusError> {
        if id.is_empty() || id.len() > MAX_ID || id.split('/').count() > MAX_SEGMENTS {
            return Err(StatusError::IdLength);
        }
        if !id.split('/').all(segment_ok) {
            return Err(StatusError::Segment);
        }
        Ok(StatusId(id.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// This path, or one beneath it.
    pub fn covers(&self, other: &StatusId) -> bool {
        other.0 == self.0 || (other.0.starts_with(&self.0) && other.0.as_bytes().get(self.0.len()) == Some(&b'/'))
    }
}

fn plain(text: &str) -> bool {
    !text.chars().any(char::is_control)
}

/// Text made plain and cut to `max` bytes on a character boundary.
pub fn fit(text: &str, max: usize) -> String {
    let mut out = String::new();
    for c in text.chars().map(|c| if c.is_control() { ' ' } else { c }) {
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    out
}

/// One status report. Build it with [`StatusRecord::new`], which checks the rules.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StatusRecord {
    pub id: StatusId,
    pub app: String,
    pub state: State,
    pub kind: Option<BlockKind>,
    pub progress: Option<u8>,
    pub title: String,
    pub msg: String,
}

impl StatusRecord {
    pub fn new(
        id: &str,
        app: &str,
        state: State,
        kind: Option<BlockKind>,
        progress: Option<u8>,
        title: &str,
        msg: &str,
    ) -> Result<StatusRecord, StatusError> {
        let id = StatusId::parse(id)?;
        if !segment_ok(app) {
            return Err(StatusError::Segment);
        }
        if progress.is_some_and(|p| p > 100) {
            return Err(StatusError::Progress);
        }
        if kind.is_some() && state != State::Blocked {
            return Err(StatusError::Kind);
        }
        if title.len() > MAX_TITLE || !plain(title) {
            return Err(StatusError::Title);
        }
        if msg.len() > MAX_MSG || !plain(msg) {
            return Err(StatusError::Msg);
        }
        Ok(StatusRecord { id, app: app.to_owned(), state, kind, progress, title: title.to_owned(), msg: msg.to_owned() })
    }
}

/// A record and the ground truth of the event it came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StatusReport {
    pub record: StatusRecord,
    pub truth: Truth,
}

/// The latest record per path.
#[derive(Clone, Debug, Default)]
pub struct Board {
    records: BTreeMap<StatusId, StatusRecord>,
}

impl Board {
    /// Replaces the record at its path whole, or, for `clear`, removes the path and its subtree.
    pub fn apply(&mut self, record: StatusRecord) {
        if record.state == State::Clear {
            let gone: Vec<StatusId> = self
                .records
                .range(record.id.clone()..)
                .map(|(k, _)| k)
                .take_while(|k| k.0.starts_with(&record.id.0))
                .filter(|k| record.id.covers(k))
                .cloned()
                .collect();
            for k in gone {
                self.records.remove(&k);
            }
        } else {
            self.records.insert(record.id.clone(), record);
        }
    }

    pub fn get(&self, id: &str) -> Option<&StatusRecord> {
        StatusId::parse(id).ok().and_then(|id| self.records.get(&id))
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn records(&self) -> impl Iterator<Item = &StatusRecord> {
        self.records.values()
    }
}

/// The app name mek's records carry.
pub const APP: &str = "mek";

fn scope_segment(scope: Scope) -> String {
    match scope {
        Scope::Tenant => "tenant".to_owned(),
        Scope::Repo(r) => format!("r{}", r.n),
        Scope::Grant(a) => format!("a{}", a.n),
    }
}

fn verdict_state(v: Verdict) -> State {
    match v {
        Verdict::Green => State::Done,
        Verdict::Red => State::Error,
        Verdict::Canceled => State::Idle,
    }
}

impl Event {
    /// The event as a status record.
    #[expect(clippy::too_many_lines, reason = "one arm per kind of event: the mapping is one-to-one")]
    pub fn status(&self) -> StatusRecord {
        let t = self.tenant.0;
        let mut path = format!("t{t}/");
        let (state, kind, progress, title): (State, Option<BlockKind>, Option<u8>, String) = match &self.kind {
            EventKind::CauseOpened { cause, kind } => {
                let _ = write!(path, "cause/{}", cause.0);
                (State::Working, None, None, cause_title(kind))
            }
            EventKind::CauseResolved { cause, .. } => {
                let _ = write!(path, "cause/{}", cause.0);
                (State::Clear, None, None, "resolved".to_owned())
            }
            EventKind::ChangeOpened { change, hunks, policy, .. } => {
                let _ = write!(path, "cr/{}", change.0);
                let rule = policy.map_or(String::new(), |p| format!(", matches {p}"));
                (State::Working, None, Some(0), format!("#{} opened: {hunks} hunks{rule}", change.0))
            }
            EventKind::PatchsetPushed { change, patchset, .. } => {
                let _ = write!(path, "cr/{}", change.0);
                (State::Working, None, Some(10), format!("#{} patchset {patchset}", change.0))
            }
            EventKind::ProvenanceRecorded { change, agent_lines, unaccounted_lines, .. } => {
                let _ = write!(path, "cr/{}", change.0);
                (State::Working, None, Some(20), format!("#{}: {agent_lines} lines by an agent, {unaccounted_lines} unaccounted", change.0))
            }
            EventKind::Restacked { change, .. } => {
                let _ = write!(path, "cr/{}", change.0);
                (State::Working, None, None, format!("#{} restacked", change.0))
            }
            EventKind::ReviewRequested { change, rule, .. } => {
                let _ = write!(path, "cr/{}", change.0);
                (
                    State::Blocked,
                    Some(BlockKind::Permission),
                    None,
                    format!("#{} needs an approval on {}", change.0, rule.unwrap_or("its content")),
                )
            }
            EventKind::ReviewHandedOff { change, .. } => {
                let _ = write!(path, "cr/{}", change.0);
                (State::Blocked, Some(BlockKind::Permission), None, format!("#{}: review handed on", change.0))
            }
            EventKind::ReviewApproved { change, .. } => {
                let _ = write!(path, "cr/{}", change.0);
                (State::Working, None, Some(60), format!("#{} approved in part", change.0))
            }
            EventKind::FindingRaised { change, blocking, text, .. } => {
                let _ = write!(path, "cr/{}", change.0);
                let state = if *blocking { State::Error } else { State::Working };
                (state, None, None, format!("#{}: {text}", change.0))
            }
            EventKind::FindingDisputed { change, .. } => {
                let _ = write!(path, "cr/{}", change.0);
                (State::Blocked, Some(BlockKind::Question), None, format!("#{}: the agent disputes a blocking finding", change.0))
            }
            EventKind::FindingSettled { change, upheld, .. } => {
                let _ = write!(path, "cr/{}", change.0);
                (State::Working, None, None, format!("#{}: finding {}", change.0, if *upheld { "upheld" } else { "dismissed" }))
            }
            EventKind::VerdictComputed { change, verdict, .. } => {
                let _ = write!(path, "cr/{}", change.0);
                (verdict_state(*verdict), None, None, format!("#{}: {verdict:?}", change.0))
            }
            EventKind::ChangeEnqueued { change, basis, .. } => {
                let _ = write!(path, "cr/{}", change.0);
                let why = match basis {
                    Basis::Green => "green".to_owned(),
                    Basis::Policy(rule) => format!("red, allowed by {rule}"),
                };
                (State::Working, None, Some(90), format!("#{} in the merge queue, {why}", change.0))
            }
            EventKind::QueueBatchFailed { culprit, batch, .. } => {
                let _ = write!(path, "cr/{}", culprit.0);
                (State::Error, None, None, format!("#{} broke a batch of {batch}", culprit.0))
            }
            EventKind::ChangeMerged { change, .. } => {
                let _ = write!(path, "cr/{}", change.0);
                (State::Done, None, Some(100), format!("#{} merged", change.0))
            }
            EventKind::ChangeStale { change, idle_days, why, .. } => {
                let _ = write!(path, "cr/{}", change.0);
                (State::Idle, None, None, format!("#{} stale for {idle_days} days: {why}", change.0))
            }
            EventKind::ChangeClosed { change, .. } => {
                let _ = write!(path, "cr/{}", change.0);
                (State::Clear, None, None, format!("#{} closed", change.0))
            }
            EventKind::RunStarted { run, change, jobs, .. } => {
                let _ = write!(path, "run/{}", run.0);
                (State::Working, None, Some(0), format!("run {} of #{}: {jobs} jobs", run.0, change.0))
            }
            EventKind::JobStarted { run, job, name, .. } => {
                let _ = write!(path, "run/{}/{}", run.0, job.0);
                (State::Working, None, Some(0), format!("{name} running"))
            }
            EventKind::JobReused { run, job, name, from_run } => {
                let _ = write!(path, "run/{}/{}", run.0, job.0);
                (State::Done, None, Some(100), format!("{name} reused from run {}", from_run.0))
            }
            EventKind::JobDeferred { run, job, name } => {
                let _ = write!(path, "run/{}/{}", run.0, job.0);
                (State::Working, None, None, format!("{name} deferred to GitHub's runners: a fork gets no machine"))
            }
            EventKind::JobWaiting { run, job, name, why } => {
                let _ = write!(path, "run/{}/{}", run.0, job.0);
                let why = match why {
                    Wait::Concurrency => "every machine of the plan is busy".to_owned(),
                    Wait::Limit(s) => format!("the {} limit is reached", scope_segment(*s)),
                };
                (State::Idle, None, None, format!("{name} waits: {why}"))
            }
            EventKind::JobFinished { run, job, name, outcome, seconds } => {
                let _ = write!(path, "run/{}/{}", run.0, job.0);
                let (state, what) = match outcome {
                    Outcome::Passed => (State::Done, "passed".to_owned()),
                    Outcome::Failed(f) => (State::Error, format!("failed: {}", f.excerpt)),
                    Outcome::Flaky { test } => (State::Error, format!("flaky test {test} failed")),
                    Outcome::Canceled => (State::Idle, "canceled".to_owned()),
                };
                (state, None, Some(100), format!("{name} {what} in {seconds}s"))
            }
            EventKind::UsageMetered { job, millicents, .. } => {
                path.push_str("billing/usage");
                (State::Working, None, None, format!("job {}: {millicents} millicents", job.0))
            }
            EventKind::RunFinished { run, verdict } => {
                let _ = write!(path, "run/{}", run.0);
                (verdict_state(*verdict), None, Some(100), format!("run {}: {verdict:?}", run.0))
            }
            EventKind::MainRed { repo, by_change, fixing, .. } => {
                let _ = write!(path, "main/r{}", repo.n);
                let who = if fixing.is_some() { "an agent is fixing it" } else { "nobody is on it" };
                (State::Error, None, None, format!("main red after #{}: {who}", by_change.0))
            }
            EventKind::MainGreen { repo, .. } => {
                let _ = write!(path, "main/r{}", repo.n);
                (State::Done, None, None, "main green".to_owned())
            }
            EventKind::FlakyTestNamed { repo, test, .. } => {
                let _ = write!(path, "flaky/r{}.{test}", repo.n);
                (State::Error, None, None, format!("test {test} is flaky: it passed and failed on the same inputs"))
            }
            EventKind::IssueOpened { issue, title, .. } => {
                let _ = write!(path, "issue/{}", issue.0);
                (State::Idle, None, None, (*title).to_owned())
            }
            EventKind::IssueClaimed { issue, .. } | EventKind::ClaimRenewed { issue, .. } => {
                let _ = write!(path, "issue/{}", issue.0);
                (State::Working, None, None, format!("issue {} claimed", issue.0))
            }
            EventKind::ClaimExpired { issue, .. } => {
                let _ = write!(path, "issue/{}", issue.0);
                (State::Idle, None, None, format!("issue {}: the claim lapsed", issue.0))
            }
            EventKind::IssueClosed { issue, .. } => {
                let _ = write!(path, "issue/{}", issue.0);
                (State::Clear, None, None, format!("issue {} closed", issue.0))
            }
            EventKind::RequestReceived { request, .. } => {
                let _ = write!(path, "request/{}", request.0);
                (State::Blocked, Some(BlockKind::Question), None, "a stranger's request".to_owned())
            }
            EventKind::RequestDeclined { request, .. } => {
                let _ = write!(path, "request/{}", request.0);
                (State::Clear, None, None, "request declined".to_owned())
            }
            EventKind::SecurityAlert { alert, kind, interrupts, .. } => {
                let _ = write!(path, "alert/{}", alert.0);
                let state = if *interrupts { State::Error } else { State::Idle };
                (state, None, None, alert_title(kind))
            }
            EventKind::AlertDelegated { alert, .. } => {
                let _ = write!(path, "alert/{}", alert.0);
                (State::Working, None, None, "delegated to an agent".to_owned())
            }
            EventKind::AlertResolved { alert, .. } => {
                let _ = write!(path, "alert/{}", alert.0);
                (State::Clear, None, None, "alert resolved".to_owned())
            }
            EventKind::PushRefused { secret, line, .. } => {
                let _ = write!(path, "push/{}", self.seq);
                (State::Error, None, None, format!("push refused: a {secret} on line {line}"))
            }
            EventKind::AdvisoryPublished { advisory, severity, summary, .. } => {
                let _ = write!(path, "advisory/{}", advisory.0);
                (State::Error, None, None, format!("advisory {}: {summary}, {severity:?}", advisory.0))
            }
            EventKind::PrivateReportOpened { report, .. } => {
                let _ = write!(path, "report/{}", report.0);
                (State::Blocked, Some(BlockKind::Question), None, "a private vulnerability report".to_owned())
            }
            EventKind::EmbargoedRun { report, passed } => {
                let _ = write!(path, "report/{}", report.0);
                (if *passed { State::Done } else { State::Error }, None, None, "the embargoed fix ran".to_owned())
            }
            EventKind::LimitNear { scope, percent } => {
                let _ = write!(path, "billing/{}", scope_segment(*scope));
                (State::Working, None, Some(*percent), format!("{percent}% of the limit"))
            }
            EventKind::LimitReached { scope } => {
                let _ = write!(path, "billing/{}", scope_segment(*scope));
                (State::Blocked, Some(BlockKind::Permission), Some(100), "limit reached: new jobs wait".to_owned())
            }
            EventKind::RaiseRequested { scope, .. } => {
                let _ = write!(path, "billing/{}", scope_segment(*scope));
                (State::Blocked, Some(BlockKind::Permission), Some(100), "an agent asks for a raise".to_owned())
            }
            EventKind::LimitRaised { scope, limit_millicents, .. } => {
                let _ = write!(path, "billing/{}", scope_segment(*scope));
                (State::Working, None, None, format!("limit raised to {limit_millicents} millicents"))
            }
            EventKind::RaiseDeclined { scope, .. } => {
                let _ = write!(path, "billing/{}", scope_segment(*scope));
                (State::Idle, None, Some(100), "raise declined: jobs wait for the month".to_owned())
            }
            EventKind::MonthReset => {
                path.push_str("billing");
                (State::Clear, None, None, "a new month".to_owned())
            }
            EventKind::SettingChanged { key, value, .. } => {
                let _ = write!(path, "settings/{key}");
                (State::Done, None, None, format!("{key} = {value}"))
            }
            EventKind::RoleChanged { person, role, .. } => {
                let _ = write!(path, "people/p{}", person.n);
                (State::Done, None, None, format!("role {role:?}"))
            }
            EventKind::GrantRenewed { agent, .. } => {
                let _ = write!(path, "agents/a{}", agent.n);
                (State::Done, None, None, "grant renewed".to_owned())
            }
            EventKind::InboxItem { item, person, kind, subject, .. } => {
                let _ = write!(path, "inbox/p{}/{}", person.n, item.0);
                let mut about = subject.repo.map_or(String::new(), |r| format!(" in r{}", r.n));
                if let Some(c) = subject.change {
                    let _ = write!(about, " #{}", c.0);
                }
                match kind {
                    crate::event::InboxKind::NeedsYou(d) => {
                        (State::Blocked, Some(BlockKind::Question), None, format!("needs you: {d:?}{about}"))
                    }
                    other => (State::Done, None, None, format!("{other:?}")),
                }
            }
            EventKind::BurstStarted { kind, repo, .. } => {
                let _ = write!(path, "burst/r{}.{kind:?}", repo.n);
                (State::Working, None, None, format!("{kind:?}"))
            }
            EventKind::BurstEnded { kind, repo } => {
                let _ = write!(path, "burst/r{}.{kind:?}", repo.n);
                (State::Clear, None, None, format!("{kind:?} over"))
            }
            EventKind::ReleaseTagged { repo, version } => {
                let _ = write!(path, "release/r{}", repo.n);
                (State::Done, None, None, format!("released 1.{version}.0"))
            }
            EventKind::Terminal { agent, session, state, change } => {
                let _ = write!(path, "agents/a{}/s{session}", agent.n);
                let on = change.map_or(String::new(), |c| format!(" on #{}", c.0));
                match state {
                    Terminal::Working { progress } => (State::Working, None, Some(*progress), format!("working{on}")),
                    Terminal::Blocked(k) => (State::Blocked, Some(*k), None, format!("waiting for {k:?}{on}")),
                    Terminal::Idle => (State::Idle, None, None, "idle".to_owned()),
                    Terminal::Done => (State::Done, None, Some(100), format!("done{on}")),
                    Terminal::Error => (State::Error, None, None, format!("stopped with an error{on}")),
                    Terminal::Clear => (State::Clear, None, None, "session closed".to_owned()),
                }
            }
        };
        let msg = match self.truth.needed {
            Some(n) => format!("needs a decision ({:?}) by {} ms", n.decision, n.deadline_ms),
            None => String::new(),
        };
        StatusRecord::new(&path, APP, state, kind, progress, &fit(&title, MAX_TITLE), &fit(&msg, MAX_MSG))
            .unwrap_or_else(|e| unreachable!("every event maps to a valid record: {e} for {path}"))
    }

    /// The record with the event's ground truth.
    pub fn report(&self) -> StatusReport {
        StatusReport { record: self.status(), truth: self.truth }
    }
}

fn cause_title(kind: &CauseKind) -> String {
    match kind {
        CauseKind::Change { root } => format!("change #{}", root.0),
        CauseKind::BadMerge { change, .. } => format!("main red after #{}", change.0),
        CauseKind::Cve { advisory } => format!("advisory {}", advisory.0),
        CauseKind::FlakyBurst { repo } => format!("flaky failures in r{}", repo.n),
        CauseKind::Incident => "an infrastructure incident".to_owned(),
        CauseKind::ReleaseDay { repo } => format!("release day in r{}", repo.n),
        CauseKind::Limit { scope } => format!("the {} limit", scope_segment(*scope)),
        CauseKind::Issue { issue } => format!("issue {}", issue.0),
        CauseKind::Request { request } => format!("request {}", request.0),
        CauseKind::Alert { alert } => format!("alert {}", alert.0),
        CauseKind::Report { report } => format!("report {}", report.0),
        CauseKind::Terminal { agent, session } => format!("agent a{} session {session}", agent.n),
        CauseKind::Admin => "administration".to_owned(),
    }
}

fn alert_title(kind: &crate::event::AlertKind) -> String {
    match kind {
        crate::event::AlertKind::Dependency { advisory, severity, reachable, .. } => {
            format!("vulnerable dependency (advisory {}, {severity:?}{})", advisory.0, if *reachable { ", reachable" } else { "" })
        }
        crate::event::AlertKind::Secret { secret } => format!("a {secret} leaked"),
        crate::event::AlertKind::PolicyDrift { what } => format!("policy drift: {what}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;
    use tear_pbt::property;

    #[test]
    fn the_limits_are_the_protocols() {
        let ok = |id: &str| StatusRecord::new(id, APP, State::Working, None, None, "", "").is_ok();
        assert!(ok("a"));
        assert!(ok(&["s"; 8].join("/")));
        assert!(!ok(&["s"; 9].join("/")));
        assert!(ok(&"x".repeat(32)));
        assert!(!ok(&"x".repeat(33)));
        assert!(!ok(&[&*"x".repeat(32); 4].join("/")), "129 bytes");
        assert!(!ok("a//b"));
        assert!(!ok("a/b c"));
        assert!(!ok(""));
        assert!(ok("A-z_0.9+"));
        let rec =
            |state, kind, progress: Option<u8>, title: &str, msg: &str| StatusRecord::new("a", APP, state, kind, progress, title, msg);
        assert_eq!(rec(State::Working, None, Some(101), "", "").expect_err("refused"), StatusError::Progress);
        assert_eq!(rec(State::Working, Some(BlockKind::Auth), None, "", "").expect_err("refused"), StatusError::Kind);
        assert!(rec(State::Blocked, Some(BlockKind::Permission), Some(100), "", "").is_ok());
        assert_eq!(rec(State::Done, None, None, &"t".repeat(193), "").expect_err("refused"), StatusError::Title);
        assert_eq!(rec(State::Done, None, None, "a\u{1b}]7501", "").expect_err("refused"), StatusError::Title);
        assert_eq!(rec(State::Done, None, None, "", &"m".repeat(2049)).expect_err("refused"), StatusError::Msg);
        assert_eq!(fit("é".repeat(200).as_str(), MAX_TITLE).len(), 192);
    }

    /// Property (tear-pbt): a board matches a reference that replaces a path's record whole and
    /// removes a path and everything beneath it on clear, and never mistakes `a/bc` for beneath `a/b`.
    #[test]
    fn the_board_replaces_whole_and_clears_subtrees() {
        let step = gens::tuple((gens::u64_range(0..=5), gens::u64_range(0..=63), gens::u64_range(0..=100)));
        property(gens::vec(step, 0..=120), |_cx, steps: Vec<(u64, u64, u64)>| {
            let segs = ["a", "b", "bc", "c"];
            let mut board = Board::default();
            let mut model: Vec<(String, StatusRecord)> = Vec::new();
            for (state, path, progress) in steps {
                let depth = 1 + (path % 3) as usize;
                let id = (0..depth).map(|d| segs[((path >> (2 * d + 2)) % 4) as usize]).collect::<Vec<_>>().join("/");
                let state = [State::Idle, State::Working, State::Blocked, State::Done, State::Error, State::Clear]
                    [usize::try_from(state).expect("0..=5")];
                let kind = (state == State::Blocked).then_some(BlockKind::Permission);
                let record =
                    StatusRecord::new(&id, APP, state, kind, Some(u8::try_from(progress).expect("0..=100")), "t", "").expect("valid");
                if state == State::Clear {
                    model.retain(|(k, _)| !(k == &id || k.starts_with(&format!("{id}/"))));
                } else if let Some(row) = model.iter_mut().find(|(k, _)| k == &id) {
                    row.1 = record.clone();
                } else {
                    model.push((id.clone(), record.clone()));
                }
                board.apply(record);
                model.sort_by(|a, b| a.0.cmp(&b.0));
                let got: Vec<(String, StatusRecord)> = board.records().map(|r| (r.id.as_str().to_owned(), r.clone())).collect();
                prop_assert_eq!(got, model.clone());
            }
        })
        .check();
    }

    /// Property: whatever the text, `fit` makes a title and a message the protocol accepts.
    #[test]
    fn fitted_text_is_always_valid() {
        property(gens::vec(gens::u64_range(0..=0x2FF), 0..=3000), |_cx, chars: Vec<u64>| {
            let text: String = chars.iter().filter_map(|c| char::from_u32(u32::try_from(*c).expect("small"))).collect();
            let r = StatusRecord::new("a/b", APP, State::Done, None, None, &fit(&text, MAX_TITLE), &fit(&text, MAX_MSG));
            prop_assert!(r.is_ok());
        })
        .check();
    }
}

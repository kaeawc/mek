//! Runs of pipelines and the jobs they call for, as docs/design.md describes them.
//!
//! - A **run** is the pipeline on one set of files. The files belong to main or to a pull request ([`Scope`]).
//! - A **job** is one call of one of mek's functions. The same call in the same run is the same job, so
//!   a program that runs again from its first line, after a restart, finds its jobs and their answers.
//! - A job can get the **answer of an earlier one** with the same [`Inputs`]. If a machine made it, only main's
//!   answers are for everyone; a pull request's are for that pull request.
//! - [`Outcome::NoAnswer`] is the machine's fault, or GitHub's, not the code's. The job gets one more attempt,
//!   and nothing of it is reused.
//!
//! One mek at a time has a run. [`Store::take_over`] gives the open ones of earlier starts ([`Boot`]) to the mek
//! that started last, and from then on what the one before still writes is refused ([`Error::Lost`]). No lease has
//! to be renewed for that, so an idle mek never asks the database.
//!
//! [`MemStore`] is the store for tests, and `PgStore` (feature `postgres`) the real one.

#[cfg(any(test, feature = "conformance"))]
pub mod conformance;
mod mem;
#[cfg(feature = "postgres")]
mod pg;

pub use mem::MemStore;
#[cfg(feature = "postgres")]
pub use pg::PgStore;

use mek_core::cache::BoxFut;
use ring::digest::{Context, SHA256};
use serde_json::Value;

pub type RunId = i64;
pub type JobId = i64;

/// The most jobs a run may have.
pub const MAX_JOBS: usize = 40;

/// How often a job is tried when the machine fails, not the code.
pub const MAX_ATTEMPTS: i16 = 2;

/// The longest arguments or value of a job, as JSON, in bytes: a pipeline's source has the same limit.
const MAX_JSON: usize = 64 << 10;
const MAX_DEPTH: usize = 64;

/// The longest summary, in characters. GitHub takes 65,535 in a check.
const MAX_SUMMARY: usize = 60_000;

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum Error {
    /// The run has ended, or another mek has it now. Whoever gets this stops, and cancels nothing.
    #[error("the run has ended or another mek has it")]
    Lost,
    #[error("a pipeline starts at most {MAX_JOBS} jobs")]
    TooManyJobs,
    /// Asked to end a run as passed that called for no job, or has one that didn't pass.
    #[error("not every job of the run passed")]
    NotPassed,
    /// The store never takes this, however often it is tried.
    #[error("{0}")]
    Refused(String),
    #[error("run store: {0}")]
    Store(String),
}

/// How a run or a job ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Failed,
    /// The machine failed, or GitHub did, so nobody knows.
    NoAnswer,
    /// Nobody needs the answer any more.
    Cancelled,
    /// Only a job: the change doesn't need it.
    Skipped,
}

impl Outcome {
    pub const ALL: &[Outcome] = &[Outcome::Passed, Outcome::Failed, Outcome::NoAnswer, Outcome::Cancelled, Outcome::Skipped];

    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Passed => "passed",
            Outcome::Failed => "failed",
            Outcome::NoAnswer => "no_answer",
            Outcome::Cancelled => "cancelled",
            Outcome::Skipped => "skipped",
        }
    }

    /// Whether a run can be green with such a job.
    pub fn is_fine(self) -> bool {
        matches!(self, Outcome::Passed | Outcome::Skipped)
    }
}

/// Whose files a run is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Scope {
    Main,
    /// The pull request with this number.
    Pull(u64),
}

impl std::fmt::Display for Scope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Scope::Main => f.write_str("main"),
            Scope::Pull(number) => write!(f, "pull/{number}"),
        }
    }
}

impl Scope {
    #[cfg_attr(not(any(test, feature = "postgres")), expect(dead_code, reason = "only a database has text"))]
    fn parse(text: &str) -> Option<Scope> {
        let scope = match text.strip_prefix("pull/") {
            Some(number) => Scope::Pull(number.parse().ok()?),
            None => Scope::Main,
        };
        (scope.to_string() == text).then_some(scope)
    }
}

/// A commit's full id.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Commit(String);

impl Commit {
    /// `None` unless `id` is 40 lowercase hex digits, or 64 as in a SHA-256 repository.
    pub fn new(id: &str) -> Option<Commit> {
        let hex = id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        (hex && matches!(id.len(), 40 | 64)).then(|| Commit(id.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What a run is about. Two with the same `repository`, `scope`, `files` and `round` are the same run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewRun {
    /// `owner/name`.
    pub repository: String,
    pub scope: Scope,
    /// The commit that has the files. For a pull request that is GitHub's merge of it into main.
    pub files: Commit,
    /// The commit that gets the checks, if there is one.
    pub head: Option<Commit>,
    /// 1, or more to run the same files again on purpose.
    pub round: i32,
}

impl NewRun {
    fn check(&self) -> Result<(), Error> {
        let short = !self.repository.is_empty() && self.repository.len() <= 200;
        if short && !self.repository.contains(char::is_control) && self.round >= 1 {
            return Ok(());
        }
        Err(Error::Refused(format!("{:.200?}, round {}, is not a run", self.repository, self.round)))
    }
}

/// One start of mek. A later one is greater, and can take over the runs of an earlier one, never the reverse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Boot(i32);

/// The right to write to a run, until another mek takes it over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    run: RunId,
    epoch: i32,
}

impl Held {
    pub fn run(self) -> RunId {
        self.run
    }
}

/// What [`Store::open`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opened {
    /// The caller runs the program.
    New(Held),
    /// There was such a run already, open or ended: a delivery that came twice.
    Known(RunId),
}

/// A digest of everything a job's answer depends on: equal inputs, equal answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Inputs([u8; 32]);

impl Inputs {
    /// `version` is mek's, which fixes that of its tools, and Rust's if the job uses it. `files` are those
    /// that the job can read, each with its path and Git's id for its content, in any order.
    pub fn new<'a>(function: &str, arguments: &Value, version: &str, files: impl IntoIterator<Item = (&'a str, &'a str)>) -> Inputs {
        let mut files: Vec<(&str, &str)> = files.into_iter().collect();
        files.sort_unstable();
        let arguments = arguments.to_string();
        let parts = [function, &arguments, version].into_iter().chain(files.into_iter().flat_map(|(path, id)| [path, id]));
        Inputs(digest(parts))
    }
}

/// SHA-256 over the parts, each after its length: no two lists of parts look the same.
fn digest<'a>(parts: impl IntoIterator<Item = &'a str>) -> [u8; 32] {
    let mut context = Context::new(&SHA256);
    for part in parts {
        context.update(&(part.len() as u64).to_be_bytes());
        context.update(part.as_bytes());
    }
    let mut out = [0; 32];
    out.copy_from_slice(context.finish().as_ref());
    out
}

/// A call of one of mek's functions.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    function: String,
    arguments: Value,
    machine: bool,
    inputs: Option<Inputs>,
    key: [u8; 32],
}

impl Call {
    /// `machine`: whether a machine makes the answer, which decides who may use it. Without `inputs` the
    /// answer is for this run alone, and no earlier one is looked for.
    ///
    /// Refuses arguments that are too long, too deep, or have a NUL, which Postgres can't store.
    pub fn new(function: &str, arguments: Value, machine: bool, inputs: Option<Inputs>) -> Result<Call, Error> {
        if function.is_empty() || !function.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(Error::Refused(format!("{function:?} is not a function's name")));
        }
        let text = storable(&arguments).map_err(|why| Error::Refused(format!("{function}: its arguments {why}")))?;
        let key = digest([function, &text]);
        Ok(Call { function: function.to_owned(), arguments, machine, inputs, key })
    }
}

/// The value as JSON, if both stores can keep it. The depth comes first: the rest works by recursion.
fn storable(value: &Value) -> Result<String, &'static str> {
    fn check(value: &Value, room: usize) -> Result<(), &'static str> {
        let Some(room) = room.checked_sub(1) else { return Err("are nested too deep") };
        let text = |s: &str| if s.contains('\0') { Err("have a NUL character") } else { Ok(()) };
        match value {
            Value::String(s) => text(s),
            Value::Array(items) => items.iter().try_for_each(|v| check(v, room)),
            Value::Object(fields) => fields.iter().try_for_each(|(k, v)| text(k).and_then(|()| check(v, room))),
            Value::Null | Value::Bool(_) | Value::Number(_) => Ok(()),
        }
    }
    check(value, MAX_DEPTH)?;
    let text = value.to_string();
    if text.len() > MAX_JSON { Err("are over 64 KiB") } else { Ok(text) }
}

/// How a job ended, and what it says.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub outcome: Outcome,
    /// What the program gets.
    pub value: Value,
    /// What people get, in the job's check.
    pub summary: String,
}

impl Answer {
    /// Cuts a long summary. Refuses a value that is too long, too deep, or has a NUL.
    pub fn new(outcome: Outcome, value: Value, summary: &str) -> Result<Answer, Error> {
        storable(&value).map_err(|why| Error::Refused(format!("a job's values {why}")))?;
        Ok(Answer { outcome, value, summary: shown(summary) })
    }

    /// Of a job that was open when its run ended.
    fn cancelled() -> Answer {
        Answer { outcome: Outcome::Cancelled, value: Value::Null, summary: "The run ended before this job did.".to_owned() }
    }
}

/// Text that both stores can keep.
fn shown(text: &str) -> String {
    text.chars().take(MAX_SUMMARY).map(|c| if c == '\0' { '\u{fffd}' } else { c }).collect()
}

/// A job as the store has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub id: JobId,
    pub function: String,
    pub arguments: Value,
    pub machine: bool,
    pub inputs: Option<Inputs>,
    /// 1, or 2 after the machine failed once.
    pub attempt: i16,
    /// `None` until it has ended.
    pub answer: Option<Answer>,
    /// The job that the answer was made for, if it was an earlier one.
    pub answer_from: Option<JobId>,
}

/// A run as the store has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub id: RunId,
    pub about: NewRun,
    /// `None` while it is open.
    pub outcome: Option<Outcome>,
    pub summary: Option<String>,
}

/// A run and its jobs.
pub type Seen = (Run, Vec<Job>);

/// Where runs and jobs are. Each method happens whole or not at all, and can be called again when its reply
/// was lost.
pub trait Store: Send + Sync {
    /// Another start of mek, later than all before it.
    fn boot(&self) -> BoxFut<'_, Result<Boot, Error>>;

    /// Starts a run, unless there is one about the same.
    fn open<'a>(&'a self, boot: Boot, run: &'a NewRun) -> BoxFut<'a, Result<Opened, Error>>;

    /// Gives the caller every open run of an earlier start, and none of its own. The mek before can still open runs
    /// until it has stopped, so once isn't enough.
    fn take_over(&self, boot: Boot) -> BoxFut<'_, Result<Vec<(Held, Run)>, Error>>;

    /// The job of this call: the one the run already has, or a new one. If it has no answer yet and an earlier
    /// job has one that it may use, it gets that. The work of a job without an answer is the caller's to do.
    ///
    /// A restart begins work without a machine again, perhaps in another version of mek, so the job then gets
    /// the new call's inputs. Work on a machine goes on, and keeps those it began with.
    fn call<'a>(&'a self, held: Held, call: &'a Call) -> BoxFut<'a, Result<Job, Error>>;

    /// Ends the job and returns it. Two cases change less:
    ///
    /// - [`Outcome::NoAnswer`] on the first attempt only counts it: the job comes back without an answer, to be
    ///   tried again.
    /// - An answer that comes twice, late, or for an earlier attempt changes nothing.
    fn finish<'a>(&'a self, held: Held, job: JobId, attempt: i16, answer: &'a Answer) -> BoxFut<'a, Result<Job, Error>>;

    /// Ends the run and cancels its open jobs. [`Outcome::Passed`] is refused ([`Error::NotPassed`], and
    /// the run stays open) unless it has a job and each one passed or was skipped.
    fn end<'a>(&'a self, held: Held, outcome: Outcome, summary: &'a str) -> BoxFut<'a, Result<(), Error>>;

    /// The run and its jobs, in the order of their calls.
    fn look(&self, run: RunId) -> BoxFut<'_, Result<Option<Seen>, Error>>;
}

/// The outcomes a run can't have.
fn run_outcome(outcome: Outcome) -> Result<(), Error> {
    if outcome == Outcome::Skipped { Err(Error::Refused("only a job can be skipped".to_owned())) } else { Ok(()) }
}

fn no_such_job(job: JobId) -> Error {
    Error::Refused(format!("the run has no job {job}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_have_one_spelling() {
        for scope in [Scope::Main, Scope::Pull(0), Scope::Pull(u64::MAX)] {
            assert_eq!(Scope::parse(&scope.to_string()), Some(scope));
        }
        for bad in ["", "Main", "main ", "pull", "pull/", "pull/05", "pull/+5", "pull/-1", "branch/main"] {
            assert_eq!(Scope::parse(bad), None, "{bad}");
        }
        assert!(Commit::new(&"a1".repeat(20)).is_some() && Commit::new(&"0".repeat(64)).is_some());
        for bad in [String::new(), "a".repeat(39), "a".repeat(41), "A".repeat(40), "g".repeat(40), "é".repeat(20)] {
            assert_eq!(Commit::new(&bad), None, "{bad}");
        }
    }

    /// Each part of the inputs counts, and none can pass for another.
    #[test]
    fn other_inputs_are_another_digest() {
        let digests = [
            Inputs::new("test", &json!({}), "1", [("a", "1"), ("b", "2")]),
            Inputs::new("lint", &json!({}), "1", [("a", "1"), ("b", "2")]),
            Inputs::new("test", &json!([]), "1", [("a", "1"), ("b", "2")]),
            Inputs::new("test", &json!({}), "2", [("a", "1"), ("b", "2")]),
            Inputs::new("test", &json!({}), "1", [("a", "1"), ("b", "3")]),
            Inputs::new("test", &json!({}), "1", [("a", "1b2")]),
            Inputs::new("test", &json!({}), "1", [("a1", "b2")]),
            Inputs::new("test", &json!({}), "1", []),
        ];
        for (i, a) in digests.iter().enumerate() {
            assert!(digests[..i].iter().all(|b| a != b), "{i}");
        }
        assert_eq!(digests[0], Inputs::new("test", &json!({}), "1", [("b", "2"), ("a", "1")]), "the order of files says nothing");
    }

    #[test]
    fn what_a_store_cant_keep_is_refused() {
        let nested = |depth: usize| (1..depth).fold(json!(1), |inside, _| json!([inside]));
        let call = |arguments: Value| Call::new("test", arguments, false, None);
        assert!(call(nested(MAX_DEPTH)).is_ok() && call(json!("x".repeat(MAX_JSON - 2))).is_ok());
        for bad in [nested(MAX_DEPTH + 1), json!("x".repeat(MAX_JSON - 1)), json!({"a": ["\0"]}), json!({"\0": 1})] {
            assert!(matches!(call(bad.clone()), Err(Error::Refused(_))));
            assert!(matches!(Answer::new(Outcome::Passed, bad, ""), Err(Error::Refused(_))));
        }
        for name in ["", "a b", "a\0", "é"] {
            assert!(Call::new(name, Value::Null, false, None).is_err(), "{name}");
        }
        let answer = Answer::new(Outcome::Failed, Value::Null, &format!("a\0b{}", "é".repeat(MAX_SUMMARY))).expect("an answer");
        assert!(answer.summary.starts_with("a\u{fffd}bé") && answer.summary.chars().count() == MAX_SUMMARY);
    }
}

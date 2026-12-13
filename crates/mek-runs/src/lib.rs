//! Runs of pipelines and the jobs they call for, as docs/design.md describes them.
//!
//! - A **run** is the pipeline on one set of files. The files belong to main or to a pull request ([`Scope`]).
//! - A **job** is one call of one of mek's functions. The same call in the same run is the same job, so
//!   a program that runs again from its first line, after a restart, finds its jobs and their answers. If another
//!   version of mek makes other calls of the same program, those are other jobs, and the old ones no longer count.
//! - A job can get the **answer of an earlier one** with the same [`Inputs`]. If a machine made it, only main's
//!   answers are for everyone; a pull request's are for that pull request.
//! - [`Outcome::NoAnswer`] is the machine's fault, or GitHub's, not the code's. The job gets one more attempt,
//!   and nothing of it is reused.
//! - An answer that turns out to be wrong can be [taken back](Store::take_back), with every copy of it.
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

/// The longest name of a repository, in bytes.
const MAX_NAME: usize = 200;

/// The longest summary, in characters. GitHub takes 65,535 in a check.
const MAX_SUMMARY: usize = 60_000;

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum Error {
    /// A later start of mek has the run now. Whoever gets this stops, and cancels nothing.
    #[error("another mek has the run")]
    Lost,
    #[error("the run has ended")]
    Ended,
    #[error("a pipeline starts at most {MAX_JOBS} jobs")]
    TooManyJobs,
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

/// What whoever ran the program knows at its end. The [`Outcome`] follows from that and from the jobs: see
/// [`Store::end`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// The program ended well.
    Done,
    /// The program is wrong, or one of its calls.
    Broken,
    /// mek, the machine or GitHub failed, so the program didn't get to its end.
    GaveUp,
    /// Nobody needs the answer any more.
    Cancelled,
}

/// The verdict on a run, the same for both stores: from the jobs that its program called for, each with its outcome
/// and whether that was taken back.
///
/// Red needs a mistake in the code that the machine's can't explain: with an answer missing, also a program that
/// broke may have done so because of it.
fn verdict(ending: Ending, jobs: &[(Option<Outcome>, bool)]) -> Outcome {
    let good = |(outcome, taken_back): &(Option<Outcome>, bool)| outcome.is_some_and(Outcome::is_fine) && !taken_back;
    let nobody_knows = jobs.iter().any(|(outcome, taken_back)| *taken_back || *outcome == Some(Outcome::NoAnswer));
    match ending {
        Ending::Cancelled => Outcome::Cancelled,
        Ending::Done if !jobs.is_empty() && jobs.iter().all(good) => Outcome::Passed,
        _ if jobs.iter().any(|(outcome, _)| *outcome == Some(Outcome::Failed)) => Outcome::Failed,
        _ if nobody_knows => Outcome::NoAnswer,
        Ending::GaveUp => Outcome::NoAnswer,
        // A program that is wrong, calls for nothing, or didn't wait for something.
        Ending::Done | Ending::Broken => Outcome::Failed,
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

/// A repository on GitHub. Its number says which it is: a name can be given to another one later.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    pub id: u64,
    /// `owner/name` when the run was opened, only to show it.
    pub name: String,
}

impl Repository {
    /// As the database has it.
    fn number(&self) -> Result<i64, Error> {
        i64::try_from(self.id).map_err(|_| Error::Refused(format!("{} is not a repository's number", self.id)))
    }
}

/// What a run is about. Two with the same `repository`, `scope`, `files` and `round` are the same run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewRun {
    pub repository: Repository,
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
        self.repository.number()?;
        let name = &self.repository.name;
        if !name.is_empty() && name.len() <= MAX_NAME && !name.contains(char::is_control) && self.round >= 1 {
            return Ok(());
        }
        Err(Error::Refused(format!("{name:.200?}, round {}, is not a run", self.round)))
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
    /// There was such a run already, this start of mek has it, and it isn't done: it is open, or nobody was told how
    /// it ended. Either a delivery came twice, or the reply to the first call was lost: then the caller doesn't run
    /// the program yet, and has to.
    Mine(Held),
    /// There was such a run already. It is done, or another start of mek has it.
    Known(RunId),
}

/// What [`Store::take_over`] found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// The caller's, in the order they were opened. One with an outcome has ended, and only has to be told.
    pub runs: Vec<(Held, Run)>,
    /// Runs that this version of mek can't read, each with the reason: a newer one wrote them before a rollback.
    /// They wait for a mek that can.
    pub unknown: Vec<(RunId, String)>,
}

/// What kind of thing Git has at a path. A job can tell them apart, so an answer depends on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    File,
    Executable,
    /// A symbolic link. Its content is only the path that it points to: what is there is another file.
    Link,
    /// A submodule. Its id is the commit, which fixes all that is in it.
    Submodule,
}

impl Kind {
    /// From Git's mode, as in GitHub's trees. `None` for a directory, which has no content of its own, and for what
    /// Git doesn't write.
    pub fn from_mode(mode: &str) -> Option<Kind> {
        match mode {
            // Git checks out the second, from before 2005, like the first.
            "100644" | "100664" => Some(Kind::File),
            "100755" => Some(Kind::Executable),
            "120000" => Some(Kind::Link),
            "160000" => Some(Kind::Submodule),
            _ => None,
        }
    }

    fn mode(self) -> &'static str {
        match self {
            Kind::File => "100644",
            Kind::Executable => "100755",
            Kind::Link => "120000",
            Kind::Submodule => "160000",
        }
    }
}

/// A file that a job can see.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct File<'a> {
    /// From the top of the repository: a file that moved is another one.
    pub path: &'a str,
    pub kind: Kind,
    /// Git's id for its content.
    pub id: &'a str,
}

impl<'a> File<'a> {
    fn parts(self) -> [&'a str; 3] {
        [self.path, self.kind.mode(), self.id]
    }
}

/// What a job's answer depends on, besides the call and its files. There is no default on purpose: whoever adds a job
/// decides each one. **`None` says that the job can't see it**, not that it doesn't matter.
#[derive(Clone, Copy, Debug)]
pub struct Facts<'a> {
    /// mek's version, which fixes that of its tools.
    pub mek: &'a str,
    /// The version of Rust.
    pub rust: Option<&'a str>,
    /// The kind of machine, if one does the work.
    pub machine: Option<&'a str>,
    /// The commit, for a job that can read its id or the history.
    pub commit: Option<&'a str>,
    /// main's newest commit, for a job that compares with it.
    pub main: Option<&'a str>,
    /// The pull request's number.
    pub pull: Option<u64>,
    /// The pull request's labels, in any order.
    pub labels: Option<&'a [&'a str]>,
    /// Every `.gitattributes` of the repository, for a job that gets a checkout: they change the bytes that it finds in
    /// the other files. Without them it gets the bytes that Git has.
    pub attributes: Option<&'a [File<'a>]>,
    /// What is outside the repository and changes by itself, by name and in any order, such as the day's list of
    /// advisories or the newest release of a crate. A job that can't name it has no [`Inputs`] at all, and its answer
    /// isn't reused.
    pub outside: &'a [(&'a str, &'a str)],
}

impl Facts<'_> {
    /// Each with its name, and lists with their length, so that none can pass for another.
    fn parts(&self) -> Vec<String> {
        let mut parts = vec!["mek".to_owned(), self.mek.to_owned()];
        let (pull, rust, machine, commit, main) = (self.pull.map(|n| n.to_string()), self.rust, self.machine, self.commit, self.main);
        for (name, value) in [("rust", rust), ("machine", machine), ("commit", commit), ("main", main), ("pull", pull.as_deref())] {
            parts.extend(value.map(|value| [name.to_owned(), value.to_owned()]).into_iter().flatten());
        }
        let mut list = |name: &str, mut items: Vec<Vec<&str>>| {
            items.sort_unstable();
            parts.extend([name.to_owned(), items.len().to_string()]);
            parts.extend(items.into_iter().flatten().map(str::to_owned));
        };
        if let Some(labels) = self.labels {
            list("labels", labels.iter().map(|label| vec![*label]).collect());
        }
        if let Some(files) = self.attributes {
            list("attributes", files.iter().map(|f| f.parts().to_vec()).collect());
        }
        list("outside", self.outside.iter().map(|(name, value)| vec![*name, *value]).collect());
        parts
    }
}

/// A digest of everything a job's answer depends on: equal inputs, equal answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Inputs([u8; 32]);

impl Inputs {
    /// `files` are all that the job can see, in any order: also what a link points to, and nothing that isn't there.
    /// `facts` is everything else.
    pub fn new<'a>(function: &str, arguments: &Value, facts: &Facts<'_>, files: impl IntoIterator<Item = File<'a>>) -> Inputs {
        let mut files: Vec<[&str; 3]> = files.into_iter().map(File::parts).collect();
        files.sort_unstable();
        let (arguments, facts) = (arguments.to_string(), facts.parts());
        let count = facts.len().to_string();
        // With their number, so that a fact can't pass for a file.
        let facts = facts.iter().map(String::as_str);
        Inputs(digest([function, &arguments, &count].into_iter().chain(facts).chain(files.into_iter().flatten())))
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
    /// The answer is wrong: see [`Store::take_back`].
    pub taken_back: bool,
}

/// A run as the store has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub id: RunId,
    pub about: NewRun,
    /// `None` while it is open.
    pub outcome: Option<Outcome>,
    pub summary: Option<String>,
    /// Whether GitHub knows how it ended: see [`Store::told`].
    pub told: bool,
}

/// A run and its jobs.
pub type Seen = (Run, Vec<Job>);

/// Where runs and jobs are. Each method happens whole or not at all. When a reply was lost, the same call again
/// changes nothing more and gives the same answer.
pub trait Store: Send + Sync {
    /// Another start of mek, later than all before it.
    fn boot(&self) -> BoxFut<'_, Result<Boot, Error>>;

    /// Starts a run, unless there is one about the same.
    fn open<'a>(&'a self, boot: Boot, run: &'a NewRun) -> BoxFut<'a, Result<Opened, Error>>;

    /// Gives the caller every run of an earlier start that isn't done, and those it has already: it goes on with the
    /// ones that it doesn't have in hand yet. A run is done when it has ended and that was told. The mek before can
    /// still open runs until it has stopped, so once isn't enough.
    fn take_over(&self, boot: Boot) -> BoxFut<'_, Result<Found, Error>>;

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

    /// Ends the run, cancels its open jobs, and returns it with its outcome. A run that had ended stays as it was.
    ///
    /// Only the jobs count that the program called for since the last start of mek. The run has
    /// [`Passed`](Outcome::Passed) if the program ended well, called for a job, and each one passed or was skipped.
    /// It has [`Failed`](Outcome::Failed) if a job failed, or if the program is wrong and no answer is missing that could
    /// explain it. Otherwise it has [`NoAnswer`](Outcome::NoAnswer), also if an answer was taken back.
    fn end<'a>(&'a self, held: Held, ending: Ending, summary: &'a str) -> BoxFut<'a, Result<Run, Error>>;

    /// Notes that GitHub knows how the run ended, so that no later start has to tell it. Whoever dies in between leaves
    /// it to the next: so telling the same twice has to change nothing. Refuses a run that is open.
    fn told(&self, held: Held) -> BoxFut<'_, Result<(), Error>>;

    /// Takes back what was found to be wrong, given one job that has it: every answer that passed with the same
    /// inputs in that repository, because another one for them would be just as wrong. If only the job's own pull
    /// request may use the answer, then only that pull request's, because its own code made it.
    ///
    /// No job gets such an answer any more, and no open run passes with it. One that is made later counts again.
    /// Returns the runs that have one, oldest first, also those that ended: their outcome stays, and whether to run
    /// them again is the caller's decision. Refuses a job that hasn't passed, because only those answers are reused.
    fn take_back(&self, job: JobId) -> BoxFut<'_, Result<Vec<RunId>, Error>>;

    /// The run and its jobs, in the order of their calls.
    fn look(&self, run: RunId) -> BoxFut<'_, Result<Option<Seen>, Error>>;
}

fn no_such_job(job: JobId) -> Error {
    Error::Refused(format!("the run has no job {job}"))
}

fn still_open(run: RunId) -> Error {
    Error::Refused(format!("run {run} is open: there is nothing to tell yet"))
}

fn nothing_to_take_back(job: JobId) -> Error {
    Error::Refused(format!("there is no job {job} that passed"))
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
        let file = |path, kind, id| File { path, kind, id };
        let (a, b) = (file("a", Kind::File, "1"), file("b", Kind::File, "2"));
        let (none, mek) = (json!({}), Facts { mek: "1", ..conformance::NO_FACTS });
        let test = |facts: Facts<'_>| Inputs::new("test", &none, &facts, [a, b]);
        let digests = [
            test(mek),
            Inputs::new("lint", &none, &mek, [a, b]),
            Inputs::new("test", &json!([]), &mek, [a, b]),
            Inputs::new("test", &none, &mek, [a, file("b", Kind::File, "3")]),
            // The same content under another path, and as another kind of thing.
            Inputs::new("test", &none, &mek, [a, file("c", Kind::File, "2")]),
            Inputs::new("test", &none, &mek, [a, file("b", Kind::Executable, "2")]),
            Inputs::new("test", &none, &mek, [a, file("b", Kind::Link, "2")]),
            Inputs::new("test", &none, &mek, [a, file("b", Kind::Submodule, "2")]),
            Inputs::new("test", &none, &mek, [a]),
            Inputs::new("test", &none, &mek, []),
            test(Facts { mek: "2", ..mek }),
            test(Facts { rust: Some("2"), ..mek }),
            test(Facts { machine: Some("2"), ..mek }),
            test(Facts { commit: Some("2"), ..mek }),
            test(Facts { main: Some("2"), ..mek }),
            test(Facts { pull: Some(2), ..mek }),
            // A job that can see the labels, and there are none.
            test(Facts { labels: Some(&[]), ..mek }),
            test(Facts { labels: Some(&["2"]), ..mek }),
            test(Facts { labels: Some(&["2", "3"]), ..mek }),
            test(Facts { attributes: Some(&[]), ..mek }),
            test(Facts { attributes: Some(&[a]), ..mek }),
            test(Facts { outside: &[("rust", "2")], ..mek }),
            test(Facts { outside: &[("2", "rust")], ..mek }),
            // What is a fact here is a file there.
            Inputs::new("test", &none, &Facts { attributes: Some(&[a, b]), ..mek }, []),
        ];
        for (i, a) in digests.iter().enumerate() {
            assert!(digests[..i].iter().all(|b| a != b), "{i}");
        }
        assert_eq!(digests[0], Inputs::new("test", &none, &mek, [b, a]), "the order of files says nothing");
        assert_eq!(digests[18], test(Facts { labels: Some(&["3", "2"]), ..mek }), "nor that of labels");
        let outside = |outside| test(Facts { outside, ..mek });
        assert_eq!(outside(&[("a", "1"), ("b", "2")]), outside(&[("b", "2"), ("a", "1")]), "nor that of other facts");
    }

    #[test]
    fn a_mode_is_gits() {
        for kind in [Kind::File, Kind::Executable, Kind::Link, Kind::Submodule] {
            assert_eq!(Kind::from_mode(kind.mode()), Some(kind));
        }
        assert_eq!(Kind::from_mode("100664"), Some(Kind::File));
        for other in ["040000", "", "644", "100600"] {
            assert_eq!(Kind::from_mode(other), None, "{other}");
        }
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

//! Runs programs, keeps their jobs in the store, and gives the verdict.

use crate::functions::{Asked, PLAN, check, short};
use crate::message::{End, Reply, Said, Start};
use crate::process::{Died, Process};
use mek_core::cache::BoxFut;
use mek_core::clock::lock;
use mek_core::retry::Sleeper;
use mek_runs::{Answer, Boot, Call, Ending, Error, Held, Inputs, Job, JobId, NewRun, Opened, Outcome, Run, RunId, Store};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinSet;

/// The longest program, and the longest arguments of a call.
pub(crate) const MAX_CODE: usize = 64 << 10;

/// The most calls of one program, the same one twice included. A run has at most 40 jobs.
const MAX_CALLS: usize = 200;

/// The most programs at once. Each may take 128 MiB, and mek's server has 1 GB.
const MAX_PROGRAMS: usize = 4;

/// A pipeline and what it is told.
#[derive(Clone, Debug)]
pub struct Program {
    pub code: String,
    /// The program's `change`.
    pub change: Value,
}

/// Why a run ends, and what people read about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ended {
    /// The store makes the outcome of it and of the jobs.
    pub ending: Ending,
    /// It repeats a stranger's text: whoever posts it has to keep that from being more than text.
    pub summary: String,
}

impl Ended {
    pub fn new(ending: Ending, summary: impl Into<String>) -> Ended {
        Ended { ending, summary: summary.into() }
    }
}

/// The rest of mek, as a run needs it.
pub trait Host: Send + Sync + 'static {
    /// The program for the run's files. Asked again after a restart. The error ends the run: [`Ending::Broken`] if
    /// there is none, [`Ending::GaveUp`] if GitHub doesn't answer.
    fn program<'a>(&'a self, run: &'a Run) -> BoxFut<'a, Result<Program, Ended>>;

    /// Everything that the call's answer depends on, or `None` if it is for this run only, also when nobody can say
    /// now. The error refuses the call, and the program gets it.
    fn inputs<'a>(&'a self, run: &'a Run, call: &'a Asked) -> BoxFut<'a, Result<Option<Inputs>, String>>;

    /// Does what the call asks for. It is dropped when the run ends or mek stops, and then begun again by the next
    /// mek: so it must change nothing that counts twice. It has to end by itself.
    fn answer<'a>(&'a self, run: &'a Run, call: &'a Asked) -> BoxFut<'a, Answer>;

    /// Tells GitHub how the run ended. It comes again after a restart that nobody had noted it before, so telling the
    /// same twice has to change nothing. After an error it comes again later: `Ok` also if GitHub will never want to
    /// know, as when mek was removed from the repository.
    fn tell<'a>(&'a self, run: &'a Run) -> BoxFut<'a, Result<(), String>>;
}

pub struct Settings {
    /// This program: each pipeline is a process of it.
    pub mek: PathBuf,
    /// How long a program may run, with its waits.
    pub whole_run: Duration,
    /// How long after its start mek looks a second time for runs of the mek before it. By then that one has
    /// stopped: `kill_timeout` in fly.toml. After an error of the store it waits as long.
    pub look_again: Duration,
}

impl Settings {
    pub fn new(mek: PathBuf) -> Settings {
        Settings { mek, whole_run: Duration::from_hours(1), look_again: Duration::from_mins(2) }
    }
}

/// Runs every open run of a store. [`Runner::run`] has to run for that; without it nothing does.
pub struct Runner<S> {
    inner: Arc<Inner<S>>,
}

struct Inner<S> {
    store: Arc<dyn Store>,
    host: Arc<dyn Host>,
    settings: Settings,
    sleeper: S,
    /// `None` until the store answers, and when mek stops.
    running: Mutex<Option<Running>>,
    room: Semaphore,
    /// The store has a run that isn't done and that this mek doesn't have in hand, or may have.
    again: Notify,
}

struct Running {
    /// Which start of mek this is.
    boot: Boot,
    programs: JoinSet<()>,
    runs: BTreeSet<RunId>,
}

impl<S: Sleeper + 'static> Runner<S> {
    pub fn new(store: Arc<dyn Store>, host: Arc<dyn Host>, settings: Settings, sleeper: S) -> Runner<S> {
        let (running, room, again) = (Mutex::default(), Semaphore::new(MAX_PROGRAMS), Notify::new());
        Runner { inner: Arc::new(Inner { store, host, settings, sleeper, running, room, again }) }
    }

    /// Starts a run unless there is one about the same files. Once this returns, the run survives a restart.
    pub async fn open(&self, run: &NewRun) -> Result<RunId, Error> {
        let inner = &self.inner;
        let boot = lock(&inner.running).as_ref().map(|running| running.boot);
        let boot = boot.ok_or_else(|| Error::Store("mek isn't ready for runs".to_owned()))?;
        let opened = inner.store.open(boot, run).await;
        if matches!(opened, Err(Error::Store(_))) {
            // Perhaps it was opened and only the reply is lost, and the caller doesn't ask again.
            inner.again.notify_one();
        }
        match opened? {
            Opened::Known(id) => Ok(id),
            Opened::New(held) | Opened::Mine(held) => {
                inner.start(boot, vec![(held, Run { id: held.run(), about: run.clone(), outcome: None, summary: None, told: false })]);
                Ok(held.run())
            }
        }
    }

    /// Takes over the runs of the mek before, and again after `look_again`, until `stop`. Then every program ends and
    /// no job is cancelled: the next mek goes on with them.
    ///
    /// It asks the store only then, and after an error of the store, so an idle mek lets the database sleep.
    pub async fn run(&self, stop: impl Future<Output = ()>) {
        tokio::select! {
            () = stop => {}
            () = self.inner.keep() => {}
        }
        // Dropping the set ends them.
        lock(&self.inner.running).take();
    }
}

impl<S: Sleeper + 'static> Inner<S> {
    async fn keep(self: &Arc<Self>) {
        let wait = || self.sleeper.sleep(self.settings.look_again);
        let boot = loop {
            match self.store.boot().await {
                Ok(boot) => break boot,
                Err(e) => tracing::warn!(error = %e, "can't run pipelines yet"),
            }
            wait().await;
        };
        *lock(&self.running) = Some(Running { boot, programs: JoinSet::new(), runs: BTreeSet::new() });
        let mut once = false;
        loop {
            match self.look(boot).await {
                Ok(()) if once => self.again.notified().await,
                Ok(()) => once = true,
                Err(e) => tracing::warn!(error = %e, "can't look for open runs"),
            }
            wait().await;
        }
    }

    /// Runs what earlier meks left, and what this one doesn't run any more after an error of the store.
    async fn look(self: &Arc<Self>, boot: Boot) -> Result<(), Error> {
        let found = self.store.take_over(boot).await?;
        for (run, why) in &found.unknown {
            tracing::warn!(run, why, "leaving a run to a newer mek");
        }
        self.start(boot, found.runs);
        Ok(())
    }

    /// Starts those that don't run yet.
    fn start(self: &Arc<Self>, boot: Boot, found: Vec<(Held, Run)>) {
        let mut running = lock(&self.running);
        // Otherwise mek stops, and the next one finds them.
        let Some(Running { programs, runs, .. }) = running.as_mut().filter(|running| running.boot == boot) else { return };
        while programs.try_join_next().is_some() {}
        for (held, run) in found {
            if !runs.insert(held.run()) {
                continue;
            }
            let mek = self.clone();
            programs.spawn(async move {
                let ended = mek.one(held, Arc::new(run)).await;
                if let Some(running) = lock(&mek.running).as_mut() {
                    running.runs.remove(&held.run());
                }
                let run = held.run();
                match ended {
                    Ok(run) => tracing::info!(run = run.id, outcome = run.outcome.map(Outcome::as_str), "a run has ended"),
                    Err(Error::Lost) => tracing::info!(run, "a newer mek has the run"),
                    Err(e) => {
                        tracing::warn!(run, error = %e, "a run goes on later");
                        mek.again.notify_one();
                    }
                }
            });
        }
    }

    /// One run to its end, and GitHub told. After an error the rest is still to do.
    async fn one(&self, held: Held, run: Arc<Run>) -> Result<Run, Error> {
        let ended = if run.outcome.is_some() { (*run).clone() } else { self.end(held, &run).await? };
        self.host.tell(&ended).await.map_err(|e| Error::Store(format!("GitHub doesn't know the end yet: {e}")))?;
        self.store.told(held).await?;
        Ok(Run { told: true, ..ended })
    }

    async fn end(&self, held: Held, run: &Arc<Run>) -> Result<Run, Error> {
        let ended = match self.play(held, run).await {
            // Two deliveries at once, and the other one's program has ended it. The store says how.
            Err(Error::Ended) => Ended::new(Ending::GaveUp, ""),
            // mek's own mistake. The next try would meet it again.
            Err(e @ (Error::Refused(_) | Error::TooManyJobs)) => Ended::new(Ending::GaveUp, format!("mek failed at the run: {e}")),
            ended => ended?,
        };
        self.store.end(held, ended.ending, &ended.summary).await
    }

    async fn play(&self, held: Held, run: &Arc<Run>) -> Result<Ended, Error> {
        let program = match self.host.program(run).await {
            Ok(program) => program,
            Err(ended) => return Ok(ended),
        };
        if program.code.len() > MAX_CODE {
            return Ok(Ended::new(Ending::Broken, format!("The pipeline is longer than {} KiB.", MAX_CODE >> 10)));
        }
        let Ok(_room) = self.room.acquire().await else { return Err(Error::Store("mek stops".to_owned())) };
        let mut process = match Process::start(&self.settings.mek, &Start { code: program.code, change: program.change }).await {
            Ok(process) => process,
            Err(e) => return Ok(Ended::new(Ending::GaveUp, format!("mek couldn't start the pipeline: {e}"))),
        };
        // After the wait for room, which isn't the program's fault.
        let mut late = pin!(tokio::time::sleep(self.settings.whole_run));
        let mut jobs = Jobs { mek: self, held, run: run.clone(), known: HashMap::new(), by_id: BTreeMap::new(), work: JoinSet::new() };
        let mut refused = Vec::new();
        let mut calls = 0_usize;
        loop {
            let next = tokio::select! {
                said = process.next() => Next::Said(said),
                Some(done) = jobs.work.join_next() => Next::Done(done),
                () = &mut late => Next::Late,
            };
            match next {
                Next::Late => {
                    let summary = format!("The pipeline took longer than {:?}.", self.settings.whole_run);
                    // With a job open nobody knows whose fault it is.
                    return Ok(Ended::new(if jobs.work.is_empty() { Ending::Broken } else { Ending::GaveUp }, summary));
                }
                Next::Said(Ok(Said::Call { id, function, arguments })) => {
                    calls = calls.saturating_add(1);
                    if calls > MAX_CALLS {
                        return Ok(Ended::new(Ending::Broken, format!("The pipeline made more than {MAX_CALLS} calls.")));
                    }
                    match jobs.call(id, &function, arguments).await? {
                        Ok(None) => {}
                        Ok(Some(value)) => process.reply(&Reply { id, value: Ok(value) }).await,
                        Err(why) => {
                            refused.push(why.clone());
                            process.reply(&Reply { id, value: Err(why) }).await;
                        }
                    }
                }
                Next::Said(Ok(Said::End(end))) => return Ok(jobs.verdict(&end, &refused)),
                Next::Said(Err(died)) => {
                    let ending = if died.programs_fault { Ending::Broken } else { Ending::GaveUp };
                    return Ok(Ended::new(ending, format!("The pipeline was stopped: {}.", died.how)));
                }
                // A panic is mek's own mistake. The next try would meet it again, so the run ends.
                Next::Done(Err(_)) => return Ok(Ended::new(Ending::GaveUp, "mek failed at one of the jobs.")),
                Next::Done(Ok(job)) => {
                    let job = job?;
                    if let Some(ended) = no_plan(&job) {
                        return Ok(ended);
                    }
                    for reply in jobs.answered(job) {
                        process.reply(&reply).await;
                    }
                }
            }
        }
    }
}

enum Next {
    Said(Result<Said, Died>),
    Done(Result<Result<Job, Error>, tokio::task::JoinError>),
    Late,
}

/// Without a plan the program can't know what to call for, and whatever it does then says nothing.
fn no_plan(job: &Job) -> Option<Ended> {
    let answer = job.answer.as_ref().filter(|a| job.function == PLAN && a.outcome != Outcome::Passed)?;
    Some(Ended::new(Ending::GaveUp, format!("There is no plan. {}", answer.summary)))
}

/// The jobs of one program, as far as it has called for them.
struct Jobs<'a, S> {
    mek: &'a Inner<S>,
    held: Held,
    run: Arc<Run>,
    /// The same call is the same job, so its work is begun once.
    known: HashMap<(String, String), JobId>,
    /// Each with the calls that wait for it.
    by_id: BTreeMap<JobId, (Job, Vec<u32>)>,
    /// Ends when it is dropped.
    work: JoinSet<Result<Job, Error>>,
}

impl<S: Sync> Jobs<'_, S> {
    /// The value if the job has an answer, `None` if the call has to wait, or why it is refused.
    async fn call(&mut self, id: u32, function: &str, arguments: Result<String, String>) -> Result<Result<Option<Value>, String>, Error> {
        let arguments = match arguments {
            Ok(arguments) if arguments.len() > MAX_CODE => Err(format!("{}: its arguments are over 64 KiB", short(function))),
            Ok(arguments) => serde_json::from_str::<Vec<Value>>(&arguments).map_err(|e| format!("{}: {e}", short(function))),
            Err(why) => Err(short(&why)),
        };
        let (arguments, asked) = match arguments.and_then(|a| Ok((Value::Array(a.clone()), check(function, a)?))) {
            Ok(call) => call,
            Err(why) => return Ok(Err(why)),
        };
        let key = (function.to_owned(), arguments.to_string());
        if let Some((job, waiting)) = self.known.get(&key).and_then(|id| self.by_id.get_mut(id)) {
            if job.answer.is_none() {
                waiting.push(id);
            }
            return Ok(Ok(value(job)));
        }
        let inputs = match &asked.skip {
            Some(_) => None,
            None => match self.mek.host.inputs(&self.run, &asked).await {
                Ok(inputs) => inputs,
                Err(why) => return Ok(Err(why)),
            },
        };
        let called = match Call::new(function, arguments, false, inputs) {
            Ok(call) => self.mek.store.call(self.held, &call).await,
            Err(e) => Err(e),
        };
        let mut job = match called {
            Ok(job) => job,
            Err(e @ (Error::Refused(_) | Error::TooManyJobs)) => return Ok(Err(e.to_string())),
            Err(e) => return Err(e),
        };
        if job.answer.is_none() {
            if let Some(why) = &asked.skip {
                let skipped = Answer::new(Outcome::Skipped, json!({"ok": true}), why)?;
                job = self.mek.store.finish(self.held, job.id, job.attempt, &skipped).await?;
            } else {
                self.begin(job.clone(), asked);
            }
        }
        self.known.insert(key, job.id);
        let now = value(&job);
        let waiting = if now.is_none() { vec![id] } else { Vec::new() };
        self.by_id.insert(job.id, (job, waiting));
        Ok(Ok(now))
    }

    /// Does the job's work, once more if mek or GitHub failed at it.
    fn begin(&mut self, mut job: Job, asked: Asked) {
        let (host, store, held, run) = (self.mek.host.clone(), self.mek.store.clone(), self.held, self.run.clone());
        self.work.spawn(async move {
            while job.answer.is_none() {
                let answer = host.answer(&run, &asked).await;
                job = store.finish(held, job.id, job.attempt, &answer).await?;
            }
            Ok(job)
        });
    }

    fn answered(&mut self, job: Job) -> Vec<Reply> {
        let Some((known, waiting)) = self.by_id.get_mut(&job.id) else { return Vec::new() };
        *known = job;
        let calls = std::mem::take(waiting).into_iter();
        calls.map(|id| Reply { id, value: Ok(value(known).unwrap_or_default()) }).collect()
    }

    /// Whether the program ended well, and what people read. How the run ends is the store's to say.
    fn verdict(&self, end: &End, refused: &[String]) -> Ended {
        let jobs: Vec<&Job> = self.by_id.values().map(|(job, _)| job).collect();
        let ended = |outcome| {
            let some = jobs.iter().filter(move |job| job.answer.as_ref().is_some_and(|a| a.outcome == outcome));
            some.map(|job| job.function.as_str()).collect::<Vec<_>>().join(", ")
        };
        let (failed, no_answer) = (ended(Outcome::Failed), ended(Outcome::NoAnswer));
        let mut broken: Vec<String> = refused.iter().map(|why| format!("mek refused a call: {why}")).collect();
        if !end.forgotten.is_empty() {
            let most = end.forgotten.iter().take(MAX_CALLS).map(|f| short(f)).collect::<Vec<_>>().join(", ");
            broken.push(format!("The pipeline didn't wait for: {most}. Is an `await` missing?"));
        }
        if end.error.is_none() && jobs.iter().all(|job| job.function == PLAN) {
            broken.push("The pipeline called for nothing, so nothing is checked.".to_owned());
        }
        let ending = if end.error.is_none() && broken.is_empty() { Ending::Done } else { Ending::Broken };
        let mut lines = broken;
        if let Some(error) = &end.error {
            lines.insert(0, format!("The pipeline failed: {}", short(error)));
        }
        if !failed.is_empty() {
            lines.push(format!("Failed: {failed}."));
        }
        if !no_answer.is_empty() {
            lines.push(format!("No answer, which isn't the code's fault: {no_answer}."));
        }
        if lines.is_empty() {
            lines.push(format!("{} jobs passed or weren't needed.", jobs.len()));
        }
        if !end.logs.is_empty() {
            lines.push(format!("The pipeline's log:\n{}", end.logs.join("\n")));
        }
        Ended::new(ending, lines.join("\n"))
    }
}

/// What the program gets.
fn value(job: &Job) -> Option<Value> {
    job.answer.as_ref().map(|a| a.value.clone())
}

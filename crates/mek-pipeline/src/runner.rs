//! Runs programs, keeps their jobs in the store, and gives the verdict.

use crate::functions::{Asked, PLAN, check};
use crate::message::{End, Reply, Said, Start};
use crate::process::Process;
use mek_core::cache::BoxFut;
use mek_core::clock::lock;
use mek_core::retry::Sleeper;
use mek_runs::{Answer, Boot, Call, Error, Held, Inputs, Job, JobId, NewRun, Opened, Outcome, Run, RunId, Store};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinSet;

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

/// How a run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ended {
    pub outcome: Outcome,
    /// For people. It repeats a stranger's text: whoever posts it has to keep that from being more than text.
    pub summary: String,
}

impl Ended {
    fn new(outcome: Outcome, summary: impl Into<String>) -> Ended {
        Ended { outcome, summary: summary.into() }
    }
}

/// The rest of mek, as a run needs it.
pub trait Host: Send + Sync + 'static {
    /// The program for the run's files. Asked again after a restart. The error ends the run.
    fn program<'a>(&'a self, run: &'a Run) -> BoxFut<'a, Result<Program, Ended>>;

    /// Everything that the call's answer depends on, or `None` if it is for this run only. The error refuses the
    /// call, and the program gets it.
    fn inputs<'a>(&'a self, run: &'a Run, call: &'a Asked) -> BoxFut<'a, Result<Option<Inputs>, String>>;

    /// Does what the call asks for. It is dropped when the run ends or mek stops, and then begun again by the next
    /// mek: so it must change nothing that counts twice. It has to end by itself.
    fn answer<'a>(&'a self, run: &'a Run, call: &'a Asked) -> BoxFut<'a, Answer>;
}

pub struct Settings {
    /// This program: each pipeline is a process of it.
    pub mek: PathBuf,
    /// How long a run may take, with its waits.
    pub whole_run: Duration,
    /// How long after its start mek looks a second time for runs of the mek before it. By then that one has
    /// stopped: `kill_timeout` in fly.toml.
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
    /// Which start of mek this is, and its programs. `None` until the store answers, and when mek stops.
    running: Mutex<Option<(Boot, JoinSet<()>)>>,
    room: Semaphore,
    /// This mek has to start over: it lost a run, or doesn't know whether it opened one.
    again: Notify,
}

impl<S: Sleeper + Clone> Runner<S> {
    pub fn new(store: Arc<dyn Store>, host: Arc<dyn Host>, settings: Settings, sleeper: S) -> Runner<S> {
        let (running, room, again) = (Mutex::default(), Semaphore::new(MAX_PROGRAMS), Notify::new());
        Runner { inner: Arc::new(Inner { store, host, settings, sleeper, running, room, again }) }
    }

    /// Starts a run unless there is one about the same files. Once this returns, the run survives a restart.
    pub async fn open(&self, run: &NewRun) -> Result<RunId, Error> {
        let inner = &self.inner;
        let boot = lock(&inner.running).as_ref().map(|(boot, _)| *boot);
        let boot = boot.ok_or_else(|| Error::Store("mek isn't ready for runs".to_owned()))?;
        let opened = inner.store.open(boot, run).await;
        if matches!(opened, Err(Error::Store(_))) {
            // Perhaps it was opened and only the reply is lost. Then nobody runs it.
            inner.again.notify_one();
        }
        match opened? {
            Opened::Known(id) => Ok(id),
            Opened::New(held) => {
                inner.start(boot, vec![(held, Run { id: held.run(), about: run.clone(), outcome: None, summary: None })]);
                Ok(held.run())
            }
        }
    }

    /// Takes over the runs of the mek before, and again after `look_again`, until `stop`. Then every program ends and
    /// no job is cancelled: the next mek goes on with them.
    ///
    /// It asks the store only then, and when something went wrong, so an idle mek lets the database sleep.
    pub async fn run(&self, stop: impl Future<Output = ()>) {
        tokio::select! {
            () = stop => {}
            () = self.inner.keep() => {}
        }
        // Dropping the set ends them.
        lock(&self.inner.running).take();
    }
}

impl<S: Sleeper + Clone> Inner<S> {
    async fn keep(self: &Arc<Self>) {
        loop {
            lock(&self.running).take();
            match self.store.boot().await {
                Ok(boot) => {
                    *lock(&self.running) = Some((boot, JoinSet::new()));
                    if self.look(boot).await.is_ok() {
                        self.sleeper.sleep(self.settings.look_again).await;
                        if self.look(boot).await.is_ok() {
                            self.again.notified().await;
                        }
                    }
                }
                Err(e) => tracing::warn!(error = %e, "can't run pipelines yet"),
            }
            // Either the store has a problem, or another mek is there, which soon stops if it is the older one.
            self.sleeper.sleep(self.settings.look_again).await;
        }
    }

    /// Takes over what earlier meks left.
    async fn look(self: &Arc<Self>, boot: Boot) -> Result<(), Error> {
        let found = self.store.take_over(boot).await;
        let found = found.inspect_err(|e| tracing::warn!(error = %e, "can't look for open runs"))?;
        if !found.is_empty() {
            tracing::info!(runs = found.len(), "taking over open runs");
        }
        self.start(boot, found);
        Ok(())
    }

    fn start(self: &Arc<Self>, boot: Boot, runs: Vec<(Held, Run)>) {
        let mut running = lock(&self.running);
        // Otherwise mek has stopped or started over meanwhile, and a later start finds them.
        let Some((now, programs)) = running.as_mut().filter(|(now, _)| *now == boot) else {
            self.again.notify_one();
            return;
        };
        debug_assert_eq!(*now, boot);
        while programs.try_join_next().is_some() {}
        for (held, run) in runs {
            let mek = self.clone();
            programs.spawn(async move {
                match mek.one(held, Arc::new(run)).await {
                    Ok(ended) => tracing::info!(run = held.run(), outcome = ended.outcome.as_str(), "a run has ended"),
                    Err(e) => {
                        tracing::warn!(run = held.run(), error = %e, "a run goes on later");
                        mek.again.notify_one();
                    }
                }
            });
        }
    }

    /// One run to its end. After an error it is still open.
    async fn one(&self, held: Held, run: Arc<Run>) -> Result<Ended, Error> {
        let ended = match tokio::time::timeout(self.settings.whole_run, self.play(held, &run)).await {
            Ok(ended) => ended?,
            Err(_) => Ended::new(Outcome::Failed, format!("The pipeline took longer than {:?}.", self.settings.whole_run)),
        };
        match self.store.end(held, ended.outcome, &ended.summary).await {
            // A job from before a restart that the program didn't call for this time.
            Err(Error::NotPassed) => {
                let ended = Ended::new(Outcome::NoAnswer, "After a restart of mek the pipeline called for other jobs than before.");
                self.store.end(held, ended.outcome, &ended.summary).await.map(|()| ended)
            }
            stored => stored.map(|()| ended),
        }
    }

    async fn play(&self, held: Held, run: &Arc<Run>) -> Result<Ended, Error> {
        let program = match self.host.program(run).await {
            Ok(program) => program,
            Err(ended) => return Ok(ended),
        };
        let Ok(_room) = self.room.acquire().await else { return Err(Error::Store("mek stops".to_owned())) };
        let mut process = match Process::start(&self.settings.mek, &Start { code: program.code, change: program.change }).await {
            Ok(process) => process,
            Err(e) => return Ok(Ended::new(Outcome::NoAnswer, format!("mek couldn't start the pipeline: {e}"))),
        };
        let mut jobs = Jobs { mek: self, held, run: run.clone(), known: HashMap::new(), by_id: BTreeMap::new(), work: JoinSet::new() };
        let mut refused = Vec::new();
        let mut calls = 0_usize;
        loop {
            tokio::select! {
                said = process.next() => match said {
                    Ok(Said::Call { id, function, arguments }) => {
                        calls = calls.saturating_add(1);
                        if calls > MAX_CALLS {
                            return Ok(Ended::new(Outcome::Failed, format!("The pipeline made more than {MAX_CALLS} calls.")));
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
                    Ok(Said::End(end)) => return Ok(jobs.verdict(&end, &refused)),
                    Err(how) => return Ok(Ended::new(Outcome::Failed, format!("The pipeline was stopped: {how}."))),
                },
                Some(done) = jobs.work.join_next() => {
                    // A panic is mek's own mistake. The next try would meet it again, so the run ends.
                    let Ok(done) = done else { return Ok(Ended::new(Outcome::NoAnswer, "mek failed at one of the jobs.")) };
                    let job = done?;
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

/// Without a plan the program can't know what to call for, and whatever it does then says nothing.
fn no_plan(job: &Job) -> Option<Ended> {
    let answer = job.answer.as_ref().filter(|a| job.function == PLAN && a.outcome != Outcome::Passed)?;
    Some(Ended::new(answer.outcome, format!("There is no plan. {}", answer.summary)))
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

impl<S> Jobs<'_, S> {
    /// The value if the job has an answer, `None` if the call has to wait, or why it is refused.
    async fn call(
        &mut self,
        id: u32,
        function: &str,
        arguments: Result<Vec<Value>, String>,
    ) -> Result<Result<Option<Value>, String>, Error> {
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

    /// mek's verdict, not the program's.
    fn verdict(&self, end: &End, refused: &[String]) -> Ended {
        let jobs: Vec<&Job> = self.by_id.values().map(|(job, _)| job).collect();
        let ended = |outcome| {
            let some = jobs.iter().filter(move |job| job.answer.as_ref().is_some_and(|a| a.outcome == outcome));
            some.map(|job| job.function.as_str()).collect::<Vec<_>>().join(", ")
        };
        let (failed, no_answer) = (ended(Outcome::Failed), ended(Outcome::NoAnswer));
        let mut red = Vec::new();
        if let Some(error) = &end.error {
            red.push(format!("The pipeline failed: {error}"));
        }
        red.extend(refused.iter().map(|why| format!("mek refused a call: {why}")));
        if end.unanswered > 0 {
            red.push(format!("The pipeline didn't wait for {} of its calls. Is an `await` missing?", end.unanswered));
        }
        if end.error.is_none() && jobs.iter().all(|job| job.function == PLAN) {
            red.push("The pipeline called for nothing, so nothing is checked.".to_owned());
        }
        if !failed.is_empty() {
            red.push(format!("Failed: {failed}."));
        }
        let outcome = match (red.is_empty(), no_answer.is_empty()) {
            (false, _) => Outcome::Failed,
            (true, false) => Outcome::NoAnswer,
            (true, true) => Outcome::Passed,
        };
        if !no_answer.is_empty() {
            red.push(format!("No answer, which isn't the code's fault: {no_answer}."));
        }
        if red.is_empty() {
            red.push(format!("{} jobs passed or weren't needed.", jobs.len()));
        }
        if !end.logs.is_empty() {
            red.push(format!("The pipeline's log:\n{}", end.logs.join("\n")));
        }
        Ended::new(outcome, red.join("\n"))
    }
}

/// What the program gets.
fn value(job: &Job) -> Option<Value> {
    job.answer.as_ref().map(|a| a.value.clone())
}

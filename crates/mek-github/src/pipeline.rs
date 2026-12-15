//! A repository's pipeline: the psychoscript program in [`FILE`], run on the files as they would be on the
//! target branch after the merge (docs/design.md, "From a push to a result").
//!
//! Each call of one of mek's functions is a job in [`mek_runs`], with a check of its own. The check [`VERDICT`] is
//! mek's, not the program's: it is green only when the program ended well, no call was refused, and every job it
//! called for passed. A program that ignores a failure, catches a refusal or calls for nothing is red.
//!
//! The program reaches only the functions in [`FUNCTIONS`], and their calls only reach mek through a channel: the
//! work, with GitHub's token, is done by the worker that runs the program.

use crate::api::{Error, File, InstallationApi, Sha};
use crate::lock::{Conclusion, Judge, Verdict, findings};
use mek_runs::{Answer, Call, Ending, Held, Job, JobId, Outcome, Run, Store};
use psychoscript::{Data, DurableFunction, HostError, HostValue, Limits, ProgramOptions, Runtime};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use tokio::sync::{mpsc, oneshot};

/// Where a repository has its pipeline.
pub(crate) const FILE: &str = "mek/pull-request.js";

/// The name of mek's verdict: the check a ruleset requires.
pub(crate) const VERDICT: &str = "mek";

/// The longest pipeline, as psychoscript's own limit on a program's source.
pub(crate) const MAX_SOURCE: usize = 64 << 10;

/// What a pipeline may call, and the options each takes. Only the functions that need no machine are here.
const FUNCTIONS: &[(&str, &[&str])] = &[("lockRules", &[])];

/// docs/design.md, "Limits". A pipeline that needs no machine has seconds of work.
fn limits() -> Limits {
    Limits {
        timeout_ms: Some(60 * 1000),
        slice_ms: Some(1000),
        max_steps: Some(1_000_000),
        max_heap_bytes: Some(16 << 20),
        max_source_bytes: Some(MAX_SOURCE),
        max_output_bytes: Some(64 << 10),
        ..Limits::default()
    }
}

/// The pipeline as it is in the files tested, or why it can't run.
pub(crate) fn source(file: File) -> Option<Result<String, Verdict>> {
    let unreadable = |why: &str| Verdict::new(Conclusion::Failure, "Pipeline not read", why);
    match file {
        File::Missing => None,
        File::TooLarge => Some(Err(unreadable(&format!("`{FILE}` is over {} KiB, the most mek runs.", MAX_SOURCE >> 10)))),
        File::Bytes(bytes) => Some(String::from_utf8(bytes.into()).map_err(|_| unreadable(&format!("`{FILE}` isn't UTF-8 text.")))),
    }
}

/// What mek posts as its verdict when GitHub didn't let it find an answer.
pub(crate) fn gave_up() -> Verdict {
    let summary = "mek couldn't read what it needs from GitHub, so it didn't run the pipeline. Push again, or close and reopen the \
                   pull request, and mek tries again.";
    Verdict::new(Conclusion::Failure, "Not judged", summary)
}

/// The verdict on a pull request that can't be merged: there are no files to test, and nothing runs.
pub(crate) fn conflict() -> Verdict {
    let summary = "This pull request can't be merged into its target, so there are no files to test and nothing ran. The push that \
                   solves the conflict starts a run.";
    Verdict::new(Conclusion::Failure, "Conflict", summary)
}

/// The name of a job's check: the function, and its arguments if it has any.
pub(crate) fn check_name(job: &Job) -> String {
    match &job.arguments {
        Value::Array(arguments) if arguments.is_empty() => format!("{VERDICT} / {}", job.function),
        arguments => format!("{VERDICT} / {} {arguments}", job.function),
    }
}

/// What a job's check says.
pub(crate) fn job_verdict(job: &Job) -> Verdict {
    let Some(answer) = &job.answer else {
        return Verdict::new(Conclusion::Failure, "No answer", "The run ended without an answer for this job.");
    };
    let conclusion = match answer.outcome {
        Outcome::Passed if answer.value["conclusion"] == "neutral" => Conclusion::Neutral,
        Outcome::Passed => Conclusion::Success,
        Outcome::Skipped => Conclusion::Neutral,
        Outcome::Failed | Outcome::NoAnswer | Outcome::Cancelled => Conclusion::Failure,
    };
    let title = answer.value["title"].as_str().map_or_else(|| answer.outcome.as_str().replace('_', " "), str::to_owned);
    Verdict::new(conclusion, title, answer.summary.clone())
}

/// What the run's outcome says, as [`VERDICT`].
pub(crate) fn run_verdict(run: &Run) -> Verdict {
    let (conclusion, title) = match run.outcome {
        Some(Outcome::Passed) => (Conclusion::Success, "Passed"),
        Some(Outcome::NoAnswer) => (Conclusion::Failure, "No answer"),
        Some(Outcome::Cancelled) => (Conclusion::Failure, "Cancelled"),
        _ => (Conclusion::Failure, "Failed"),
    };
    Verdict::new(conclusion, title, run.summary.clone().unwrap_or_default())
}

/// A call of the program, for the worker.
enum Request {
    Start { function: &'static str, arguments: Option<Value>, reply: oneshot::Sender<Result<JobId, String>> },
    Wait { job: Option<JobId>, reply: oneshot::Sender<Result<Value, String>> },
}

fn refuse(message: String) -> HostValue {
    HostError::located("TypeError", message)
}

/// What the program gets when mek, not the program, failed: the run isn't judged, and is run again.
const MEK_FAILED: &str = "mek failed to do this, and will run the pipeline again";

fn function(name: &'static str, requests: &mpsc::UnboundedSender<Request>) -> DurableFunction {
    let (start, wait) = (requests.clone(), requests.clone());
    DurableFunction::new(
        move |args, _| {
            let arguments = HostValue::array(args).to_json();
            let (reply, answer) = oneshot::channel();
            let sent = start.send(Request::Start { function: name, arguments, reply });
            async move {
                sent.map_err(|_| refuse(MEK_FAILED.to_owned()))?;
                let job = answer.await.map_err(|_| refuse(MEK_FAILED.to_owned()))?.map_err(refuse)?;
                Ok(Data::from(json!(job)))
            }
        },
        move |data, _| {
            let (reply, answer) = oneshot::channel();
            let sent = wait.send(Request::Wait { job: data.to_json().as_i64(), reply });
            async move {
                sent.map_err(|_| refuse(MEK_FAILED.to_owned()))?;
                let value = answer.await.map_err(|_| refuse(MEK_FAILED.to_owned()))?.map_err(refuse)?;
                Ok(HostValue::from_json(&value))
            }
        },
        // A job that the program doesn't wait for has no answer when the run ends, so the run is red.
        |_, _| async {},
    )
}

/// Checks a call: one object of options at most, and only those the function has.
fn arguments(name: &str, options: &[&str], arguments: Option<Value>) -> Result<Value, String> {
    let arguments = arguments.ok_or_else(|| format!("{name}: takes only data"))?;
    match arguments.as_array().map(Vec::as_slice) {
        Some([]) => {}
        Some([Value::Object(fields)]) => {
            if let Some(key) = fields.keys().find(|key| !options.contains(&key.as_str())) {
                return Err(format!("{name}: there is no option `{key:.100}`"));
            }
        }
        _ => return Err(format!("{name}: takes one object of options")),
    }
    Ok(arguments)
}

/// What a run needs from the worker.
pub(crate) struct Context<'a> {
    pub(crate) github: &'a InstallationApi<'a>,
    pub(crate) judge: &'a Judge,
    pub(crate) store: &'a dyn Store,
    pub(crate) held: Held,
    /// The target's commit that the merge was made on.
    pub(crate) base: &'a Sha,
    /// GitHub's merge: the files tested.
    pub(crate) merge: &'a Sha,
    /// What the program gets as `change`.
    pub(crate) change: Value,
}

/// What the worker learned while the program ran.
#[derive(Default)]
struct Ran {
    jobs: BTreeMap<JobId, Job>,
    refused: Vec<String>,
    /// mek's own failure, or GitHub's: the run isn't ended, and is tried again.
    failure: Option<Error>,
}

impl Context<'_> {
    /// Runs the program, does what it calls for, and ends the run. An error leaves the run open, for the next try.
    pub(crate) async fn run(&self, source: &str) -> Result<Run, Error> {
        let (requests, mut calls) = mpsc::unbounded_channel();
        let runtime = Runtime::make()
            .limits(limits())
            .globals(move |_| FUNCTIONS.iter().map(|(name, _)| (*name, HostValue::from(function(name, &requests)))).collect::<Vec<_>>());
        let options = ProgramOptions::new().run_id(self.held.run().to_string()).bindings([("change", self.change.clone())]);
        let program = runtime.program(source, &options);
        let mut ran = Ran::default();
        let mut running = std::pin::pin!(program.run_async());
        // One call at a time: the program waits for its answers anyway, and none of these needs a machine.
        let outcome = loop {
            tokio::select! {
                biased;
                Some(call) = calls.recv() => self.answer(call, &mut ran).await,
                outcome = &mut running => break outcome,
            }
        };
        if let Some(failure) = ran.failure {
            return Err(failure);
        }
        let error = match &outcome {
            Ok(outcome) => outcome.result.as_ref().err().map(|e| format!("{}: {}", e.kind.name(), e.message_lossy())),
            Err(interrupted) => Some(format!("interrupted: {interrupted:?}")),
        };
        let ending = if error.is_none() && ran.refused.is_empty() { Ending::Done } else { Ending::Broken };
        let summary = summary(error.as_deref(), &ran.refused, &ran.jobs);
        self.store.end(self.held, ending, &summary).await.map_err(Error::Runs)
    }

    async fn answer(&self, call: Request, ran: &mut Ran) {
        match call {
            Request::Start { function, arguments, reply } => {
                let _ = reply.send(self.start(function, arguments, ran).await);
            }
            Request::Wait { job, reply } => {
                let _ = reply.send(self.wait(job, ran).await);
            }
        }
    }

    async fn start(&self, function: &str, given: Option<Value>, ran: &mut Ran) -> Result<JobId, String> {
        let options = FUNCTIONS.iter().find(|(name, _)| *name == function).map_or(&[][..], |(_, options)| *options);
        let call = arguments(function, options, given).and_then(|a| Call::new(function, a, false, None).map_err(|e| e.to_string()));
        let job = match call {
            Ok(call) => self.store.call(self.held, &call).await,
            Err(refused) => Err(mek_runs::Error::Refused(refused)),
        };
        match job {
            Ok(job) => {
                let id = job.id;
                ran.jobs.insert(id, job);
                Ok(id)
            }
            Err(refused @ (mek_runs::Error::Refused(_) | mek_runs::Error::TooManyJobs)) => {
                ran.refused.push(refused.to_string());
                Err(refused.to_string())
            }
            Err(error) => {
                ran.failure.get_or_insert(Error::Runs(error));
                Err(MEK_FAILED.to_owned())
            }
        }
    }

    async fn wait(&self, id: Option<JobId>, ran: &mut Ran) -> Result<Value, String> {
        let Some(job) = id.and_then(|id| ran.jobs.get(&id)).cloned() else { return Err(MEK_FAILED.to_owned()) };
        if let Some(answer) = &job.answer {
            return Ok(answer.value.clone());
        }
        let answer = match job.function.as_str() {
            "lockRules" => self.lock_rules().await,
            _ => Err(Error::Runs(mek_runs::Error::Refused(format!("mek has no function {}", job.function)))),
        };
        let done = match answer {
            Ok(answer) => self.store.finish(self.held, job.id, job.attempt, &answer).await.map_err(Error::Runs),
            Err(error) => Err(error),
        };
        match done {
            Ok(job) => {
                let value = job.answer.as_ref().map_or(Value::Null, |answer| answer.value.clone());
                ran.jobs.insert(job.id, job);
                Ok(value)
            }
            Err(error) => {
                ran.failure.get_or_insert(error);
                Err(MEK_FAILED.to_owned())
            }
        }
    }

    /// The root `Cargo.lock` of the target, and of the merge.
    async fn lock_rules(&self) -> Result<Answer, Error> {
        let verdict = self.judge.judge(self.github.lockfile(self.base).await?, self.github.lockfile(self.merge).await?).await?;
        let outcome = if verdict.conclusion == Conclusion::Failure { Outcome::Failed } else { Outcome::Passed };
        let value = json!({
            "ok": outcome == Outcome::Passed,
            "conclusion": verdict.conclusion.as_str(),
            "title": verdict.title,
        });
        Answer::new(outcome, value, &verdict.summary).map_err(Error::Runs)
    }
}

/// What [`VERDICT`] says: why the run isn't green, then each job. The program's error and the refusals quote the
/// pipeline, so they are only text.
fn summary(error: Option<&str>, refused: &[String], jobs: &BTreeMap<JobId, Job>) -> String {
    let mut out = String::new();
    if let Some(error) = error {
        out.push_str("The pipeline didn't end well.\n\n");
        out.push_str(&findings(&[("Error", &[error.to_owned()])]));
    }
    if !refused.is_empty() {
        out.push_str("mek refused a call. That is red, also when the program goes on.\n\n");
        out.push_str(&findings(&[("Refused", refused)]));
    }
    if jobs.is_empty() {
        out.push_str("The pipeline called for nothing, so it checked nothing.\n");
    }
    let lines: Vec<String> =
        jobs.values().map(|job| format!("{}: {}", job.function, job.answer.as_ref().map_or("no answer", |a| a.outcome.as_str()))).collect();
    out.push_str(&findings(&[("Jobs", &lines)]));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_takes_only_its_options() {
        let ok = |given: Value| arguments("f", &["when"], Some(given));
        assert!(ok(json!([])).is_ok() && ok(json!([{ "when": true }])).is_ok());
        assert_eq!(ok(json!([{ "version": "1" }])), Err("f: there is no option `version`".to_owned()));
        assert!(ok(json!([1])).is_err() && ok(json!([{}, {}])).is_err() && arguments("f", &[], None).is_err());
    }
}

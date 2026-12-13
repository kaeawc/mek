//! In-memory [`Store`], for tests: the same rules as Postgres, and nothing left after a restart.

use crate::{
    Answer, Boot, Call, Error, Held, Job, JobId, MAX_ATTEMPTS, MAX_JOBS, NewRun, Opened, Outcome, Run, RunId, Scope, Seen, Store,
    no_such_job, run_outcome, shown,
};
use mek_core::cache::BoxFut;
use mek_core::clock::lock;
use std::collections::BTreeMap;
use std::sync::Mutex;

#[derive(Default)]
pub struct MemStore {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    runs: BTreeMap<RunId, Row>,
    jobs: i64,
    boots: i32,
}

struct Row {
    run: Run,
    epoch: i32,
    /// With each job's key, in the order of the calls.
    jobs: Vec<([u8; 32], Job)>,
}

impl Inner {
    fn held(&mut self, held: Held) -> Result<&mut Row, Error> {
        self.runs.get_mut(&held.run).filter(|row| row.epoch == held.epoch && row.run.outcome.is_none()).ok_or(Error::Lost)
    }

    /// The newest answer that a job of `repository` and `scope` may use.
    fn answer(&self, call: &Call, repository: &str, scope: Scope) -> Option<(JobId, Answer)> {
        let inputs = call.inputs?;
        let runs = self.runs.values().filter(|row| row.run.about.repository == repository);
        let jobs = runs.flat_map(|row| row.jobs.iter().map(move |(_, job)| (row.run.about.scope, job)));
        jobs.filter(|(whose, job)| {
            job.inputs == Some(inputs) && job.answer_from.is_none() && (!job.machine || *whose == Scope::Main || *whose == scope)
        })
        .filter_map(|(_, job)| Some((job.id, job.answer.clone().filter(|a| a.outcome == Outcome::Passed)?)))
        .max_by_key(|(id, _)| *id)
    }

    fn open(&mut self, boot: Boot, run: &NewRun) -> Opened {
        let same = |row: &&Row| {
            let about = &row.run.about;
            (&about.repository, about.scope, &about.files, about.round) == (&run.repository, run.scope, &run.files, run.round)
        };
        if let Some(row) = self.runs.values().find(same) {
            return Opened::Known(row.run.id);
        }
        let id = self.runs.last_key_value().map_or(1, |(id, _)| id + 1);
        let row = Row { run: Run { id, about: run.clone(), outcome: None, summary: None }, epoch: boot.0, jobs: Vec::new() };
        self.runs.insert(id, row);
        Opened::New(Held { run: id, epoch: boot.0 })
    }

    fn call(&mut self, held: Held, call: &Call) -> Result<Job, Error> {
        let row = self.held(held)?;
        let (repository, scope) = (row.run.about.repository.clone(), row.run.about.scope);
        let known = row.jobs.iter().position(|(key, _)| *key == call.key);
        if let Some(n) = known {
            let job = &row.jobs[n].1;
            if job.answer.is_some() || job.machine {
                return Ok(job.clone());
            }
        } else if row.jobs.len() >= MAX_JOBS {
            return Err(Error::TooManyJobs);
        }
        let (answer_from, answer) = self.answer(call, &repository, scope).unzip();
        let next = self.jobs + 1;
        let row = self.held(held)?;
        let n = known.unwrap_or(row.jobs.len());
        if known.is_none() {
            let job = Job {
                id: next,
                function: call.function.clone(),
                arguments: call.arguments.clone(),
                machine: call.machine,
                inputs: call.inputs,
                attempt: 1,
                answer: None,
                answer_from: None,
            };
            row.jobs.push((call.key, job));
        }
        let job = &mut row.jobs[n].1;
        (job.machine, job.inputs, job.answer, job.answer_from) = (call.machine, call.inputs, answer, answer_from);
        let job = job.clone();
        self.jobs = self.jobs.max(job.id);
        Ok(job)
    }

    fn finish(&mut self, held: Held, job: JobId, attempt: i16, answer: &Answer) -> Result<Job, Error> {
        let row = self.held(held)?;
        let job = row.jobs.iter_mut().map(|(_, j)| j).find(|j| j.id == job).ok_or_else(|| no_such_job(job))?;
        if job.answer.is_none() && job.attempt == attempt {
            if answer.outcome == Outcome::NoAnswer && attempt < MAX_ATTEMPTS {
                job.attempt += 1;
            } else {
                job.answer = Some(answer.clone());
            }
        }
        Ok(job.clone())
    }

    fn end(&mut self, held: Held, outcome: Outcome, summary: &str) -> Result<(), Error> {
        run_outcome(outcome)?;
        let row = self.held(held)?;
        let fine = |job: &Job| job.answer.as_ref().is_some_and(|a| a.outcome.is_fine());
        if outcome == Outcome::Passed && (row.jobs.is_empty() || !row.jobs.iter().all(|(_, job)| fine(job))) {
            return Err(Error::NotPassed);
        }
        for (_, job) in &mut row.jobs {
            job.answer.get_or_insert_with(Answer::cancelled);
        }
        (row.run.outcome, row.run.summary) = (Some(outcome), Some(shown(summary)));
        Ok(())
    }

    fn take_over(&mut self, boot: Boot) -> Vec<(Held, Run)> {
        let open = self.runs.values_mut().filter(|row| row.run.outcome.is_none() && row.epoch < boot.0);
        open.map(|row| {
            row.epoch = boot.0;
            (Held { run: row.run.id, epoch: row.epoch }, row.run.clone())
        })
        .collect()
    }
}

fn ready<'a, T: Send + 'a>(value: T) -> BoxFut<'a, T> {
    Box::pin(std::future::ready(value))
}

impl Store for MemStore {
    fn boot(&self) -> BoxFut<'_, Result<Boot, Error>> {
        let mut inner = lock(&self.inner);
        inner.boots += 1;
        ready(Ok(Boot(inner.boots)))
    }

    fn open<'a>(&'a self, boot: Boot, run: &'a NewRun) -> BoxFut<'a, Result<Opened, Error>> {
        ready(run.check().map(|()| lock(&self.inner).open(boot, run)))
    }

    fn take_over(&self, boot: Boot) -> BoxFut<'_, Result<Vec<(Held, Run)>, Error>> {
        ready(Ok(lock(&self.inner).take_over(boot)))
    }

    fn call<'a>(&'a self, held: Held, call: &'a Call) -> BoxFut<'a, Result<Job, Error>> {
        ready(lock(&self.inner).call(held, call))
    }

    fn finish<'a>(&'a self, held: Held, job: JobId, attempt: i16, answer: &'a Answer) -> BoxFut<'a, Result<Job, Error>> {
        ready(lock(&self.inner).finish(held, job, attempt, answer))
    }

    fn end<'a>(&'a self, held: Held, outcome: Outcome, summary: &'a str) -> BoxFut<'a, Result<(), Error>> {
        ready(lock(&self.inner).end(held, outcome, summary))
    }

    fn look(&self, run: RunId) -> BoxFut<'_, Result<Option<Seen>, Error>> {
        let inner = lock(&self.inner);
        ready(Ok(inner.runs.get(&run).map(|row| (row.run.clone(), row.jobs.iter().map(|(_, job)| job.clone()).collect()))))
    }
}

//! In-memory [`Store`], for tests: the same rules as Postgres, and nothing left after a restart.

use crate::{
    Answer, Boot, Call, Ending, Error, Found, Held, Job, JobId, MAX_ATTEMPTS, MAX_JOBS, NewRun, Opened, Outcome, Run, RunId, Scope, Seen,
    Store, no_such_job, nothing_to_take_back, shown, still_open, verdict,
};
use mek_core::cache::BoxFut;
use mek_core::clock::lock;
use std::collections::{BTreeMap, BTreeSet};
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
    /// In the order of the calls.
    jobs: Vec<Entry>,
}

struct Entry {
    key: [u8; 32],
    /// The start of mek that last called for it.
    called: i32,
    job: Job,
}

impl Inner {
    fn held(&mut self, held: Held) -> Result<&mut Row, Error> {
        let row = self.runs.get_mut(&held.run).filter(|row| row.epoch == held.epoch).ok_or(Error::Lost)?;
        if row.run.outcome.is_some() { Err(Error::Ended) } else { Ok(row) }
    }

    /// The newest answer that a job of `repository` and `scope` may use.
    fn answer(&self, call: &Call, repository: u64, scope: Scope) -> Option<(JobId, Answer)> {
        let inputs = call.inputs?;
        let runs = self.runs.values().filter(|row| row.run.about.repository.id == repository);
        let jobs = runs.flat_map(|row| row.jobs.iter().map(move |entry| (row.run.about.scope, &entry.job)));
        jobs.filter(|(whose, job)| {
            let first = job.answer_from.is_none() && !job.taken_back;
            job.inputs == Some(inputs) && first && (!job.machine || *whose == Scope::Main || *whose == scope)
        })
        .filter_map(|(_, job)| Some((job.id, job.answer.clone().filter(|a| a.outcome == Outcome::Passed)?)))
        .max_by_key(|(id, _)| *id)
    }

    fn open(&mut self, boot: Boot, run: &NewRun) -> Opened {
        let same = |row: &&Row| {
            let about = &row.run.about;
            (about.repository.id, about.scope, &about.files, about.round) == (run.repository.id, run.scope, &run.files, run.round)
        };
        if let Some(row) = self.runs.values().find(same) {
            let held = Held { run: row.run.id, epoch: row.epoch };
            let mine = !row.run.told && held.epoch == boot.0;
            return if mine { Opened::Mine(held) } else { Opened::Known(held.run) };
        }
        let id = self.runs.last_key_value().map_or(1, |(id, _)| id + 1);
        let row = Row { run: Run { id, about: run.clone(), outcome: None, summary: None, told: false }, epoch: boot.0, jobs: Vec::new() };
        self.runs.insert(id, row);
        Opened::New(Held { run: id, epoch: boot.0 })
    }

    fn call(&mut self, held: Held, call: &Call) -> Result<Job, Error> {
        let row = self.held(held)?;
        if row.jobs.iter().filter(|e| e.called == held.epoch && e.key != call.key).count() >= MAX_JOBS {
            return Err(Error::TooManyJobs);
        }
        let (repository, scope) = (row.run.about.repository.id, row.run.about.scope);
        let known = row.jobs.iter().position(|e| e.key == call.key);
        if let Some(entry) = known.map(|n| &mut row.jobs[n]) {
            entry.called = held.epoch;
            if entry.job.answer.is_some() || entry.job.machine {
                return Ok(entry.job.clone());
            }
        }
        let (answer_from, answer) = self.answer(call, repository, scope).unzip();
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
                taken_back: false,
            };
            row.jobs.push(Entry { key: call.key, called: held.epoch, job });
        }
        let job = &mut row.jobs[n].job;
        (job.machine, job.inputs, job.answer, job.answer_from) = (call.machine, call.inputs, answer, answer_from);
        let job = job.clone();
        self.jobs = self.jobs.max(job.id);
        Ok(job)
    }

    fn finish(&mut self, held: Held, job: JobId, attempt: i16, answer: &Answer) -> Result<Job, Error> {
        let row = self.held(held)?;
        let job = row.jobs.iter_mut().map(|e| &mut e.job).find(|j| j.id == job).ok_or_else(|| no_such_job(job))?;
        if job.answer.is_none() && job.attempt == attempt {
            if answer.outcome == Outcome::NoAnswer && attempt < MAX_ATTEMPTS {
                job.attempt += 1;
            } else {
                job.answer = Some(answer.clone());
            }
        }
        Ok(job.clone())
    }

    fn end(&mut self, held: Held, ending: Ending, summary: &str) -> Result<Run, Error> {
        match self.held(held) {
            Ok(row) => {
                let called = row.jobs.iter().filter(|e| e.called == held.epoch);
                let jobs: Vec<_> = called.map(|e| (e.job.answer.as_ref().map(|a| a.outcome), e.job.taken_back)).collect();
                for entry in &mut row.jobs {
                    entry.job.answer.get_or_insert_with(Answer::cancelled);
                }
                (row.run.outcome, row.run.summary) = (Some(verdict(ending, &jobs)), Some(shown(summary)));
                Ok(row.run.clone())
            }
            Err(Error::Ended) => Ok(self.runs[&held.run].run.clone()),
            Err(e) => Err(e),
        }
    }

    fn jobs(&self) -> impl Iterator<Item = (&NewRun, &Job)> {
        self.runs.values().flat_map(|row| row.jobs.iter().map(move |e| (&row.run.about, &e.job)))
    }

    fn take_back(&mut self, id: JobId) -> Result<Vec<RunId>, Error> {
        let passed = |job: &Job| job.answer.as_ref().is_some_and(|a| a.outcome == Outcome::Passed);
        let (about, job) = self.jobs().find(|(_, job)| job.id == id && passed(job)).ok_or_else(|| nothing_to_take_back(id))?;
        let (repository, scope, inputs) = (about.repository.id, about.scope, job.inputs);
        let own = |from| self.jobs().any(|(about, job)| job.id == from && about.scope == scope);
        let everyones = !job.machine || scope == Scope::Main || job.answer_from.is_some_and(|from| !own(from));
        let same = move |about: &NewRun, job: &Job| {
            let whose = about.repository.id == repository && (everyones || about.scope == scope);
            whose && passed(job) && (job.id == id || (inputs.is_some() && job.inputs == inputs))
        };
        if !job.taken_back {
            // The first answers, and then the copies of those that are gone.
            for copies in [false, true] {
                let alive = self.jobs().filter(|(_, job)| job.answer_from.is_none() && !job.taken_back).map(|(_, job)| job.id);
                let alive: BTreeSet<JobId> = alive.collect();
                for row in self.runs.values_mut() {
                    for job in row.jobs.iter_mut().map(|e| &mut e.job).filter(|job| job.answer_from.is_some() == copies) {
                        let copy_of_good = job.answer_from.is_some_and(|from| alive.contains(&from));
                        job.taken_back |= same(&row.run.about, job) && !copy_of_good;
                    }
                }
            }
        }
        let has = |row: &&Row| row.jobs.iter().any(|e| e.job.taken_back && same(&row.run.about, &e.job));
        Ok(self.runs.values().filter(has).map(|row| row.run.id).collect())
    }

    fn take_over(&mut self, boot: Boot) -> Found {
        let open = self.runs.values_mut().filter(|row| !row.run.told && row.epoch <= boot.0);
        let take = |row: &mut Row| {
            row.epoch = boot.0;
            (Held { run: row.run.id, epoch: row.epoch }, row.run.clone())
        };
        Found { runs: open.map(take).collect(), unknown: Vec::new() }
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

    fn take_over(&self, boot: Boot) -> BoxFut<'_, Result<Found, Error>> {
        ready(Ok(lock(&self.inner).take_over(boot)))
    }

    fn call<'a>(&'a self, held: Held, call: &'a Call) -> BoxFut<'a, Result<Job, Error>> {
        ready(lock(&self.inner).call(held, call))
    }

    fn finish<'a>(&'a self, held: Held, job: JobId, attempt: i16, answer: &'a Answer) -> BoxFut<'a, Result<Job, Error>> {
        ready(lock(&self.inner).finish(held, job, attempt, answer))
    }

    fn end<'a>(&'a self, held: Held, ending: Ending, summary: &'a str) -> BoxFut<'a, Result<Run, Error>> {
        ready(lock(&self.inner).end(held, ending, summary))
    }

    fn told(&self, held: Held) -> BoxFut<'_, Result<(), Error>> {
        let mut inner = lock(&self.inner);
        ready(match inner.held(held) {
            Ok(_) => Err(still_open(held.run)),
            Err(Error::Ended) => {
                inner.runs.get_mut(&held.run).expect("held").run.told = true;
                Ok(())
            }
            Err(e) => Err(e),
        })
    }

    fn take_back(&self, job: JobId) -> BoxFut<'_, Result<Vec<RunId>, Error>> {
        ready(lock(&self.inner).take_back(job))
    }

    fn look(&self, run: RunId) -> BoxFut<'_, Result<Option<Seen>, Error>> {
        let inner = lock(&self.inner);
        ready(Ok(inner.runs.get(&run).map(|row| (row.run.clone(), row.jobs.iter().map(|e| e.job.clone()).collect()))))
    }
}

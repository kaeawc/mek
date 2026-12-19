//! Jobs waiting for a machine or running on one: what mek's `/machine/jobs/*` routes serve (`mek-server`'s
//! `machine_jobs`) and what a [`Dispatcher`](crate::dispatch::Dispatcher) posts and waits on.
//!
//! The board is in memory: a job whose mek restarts is lost, its booking stays open until the sweep
//! stops its machine, and the job is asked for again. A run's jobs are short (an hour at most), so
//! this costs one job's time, not a run's correctness.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use mek_core::clock::lock;
use tokio::sync::watch;

use crate::job::{self, MAX_LOG, Report, Spec};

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

    /// Whether `presented` is job `id`'s token and the job is here. The token is checked first, in constant
    /// time; an unknown job and a wrong token answer alike.
    pub fn known(&self, id: &str, presented: &str) -> bool {
        job::verify(&self.secret, id, presented) && lock(&self.jobs).contains_key(id)
    }

    /// Job `id`'s spec.
    pub fn spec(&self, id: &str) -> Option<Spec> {
        lock(&self.jobs).get(id).map(|e| e.spec.clone())
    }

    /// Adds `piece` to job `id`'s log, dropping what is past [`MAX_LOG`]; `false` for an unknown job.
    pub fn append(&self, id: &str, piece: &[u8]) -> bool {
        let mut jobs = lock(&self.jobs);
        let Some(e) = jobs.get_mut(id) else { return false };
        let take = MAX_LOG.saturating_sub(e.log.len()).min(piece.len());
        e.log.extend_from_slice(&piece[..take]);
        e.dropped = e.dropped.saturating_add(piece.len().saturating_sub(take));
        true
    }

    /// Job `id`'s report. The first counts: a second changes nothing. `false` for an unknown job.
    pub fn finish(&self, id: &str, report: Report) -> bool {
        let jobs = lock(&self.jobs);
        let Some(e) = jobs.get(id) else { return false };
        e.report.send_if_modified(|r| {
            if r.is_some() {
                return false;
            }
            *r = Some(report);
            true
        });
        true
    }

    /// Job `id`'s log so far, and how many bytes past [`MAX_LOG`] were dropped.
    pub fn log(&self, id: &str) -> Option<(Vec<u8>, usize)> {
        lock(&self.jobs).get(id).map(|e| (e.log.clone(), e.dropped))
    }

    /// Forgets job `id`: its machine's later calls are refused.
    pub fn forget(&self, id: &str) {
        lock(&self.jobs).remove(id);
    }
}

//! The seam to mek-cli and the app: what they ask a forge, answered from the simulation.
//!
//! [`Forge`] is the read side of every surface (changes, runs and their logs, the merge queue, main's
//! health, issues, alerts, the inbox, billing) plus the run operations mek-cli has today (rerun and
//! cancel). [`Simulation`] implements it. [`Twin`] shares one simulation between threads and keeps
//! it caught up with a clock, so a server or `mek … --fake` can answer from a world that moves in
//! real time, faster, or step by step.

use crate::config::Plan;
use crate::event::{AlertId, CauseId, ChangeId, Event, IssueId, JobId, Outcome, RunId, Verdict};
use crate::pace::Paced;
use crate::sim::{InboxEntry, RunSummary, Simulation};
use crate::universe::{Actor, AgentId, PersonId, RepoId, TenantId, Universe};
use mek_core::clock::{SharedClock, lock};
use serde::Serialize;
use std::sync::Mutex;

/// An open change, as its page leads with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChangeView {
    pub id: ChangeId,
    pub repo: RepoId,
    pub author: Actor,
    pub patchset: u16,
    pub below: Option<ChangeId>,
    pub fork: bool,
    pub policy: Option<&'static str>,
    pub verdict: Option<Verdict>,
    pub queued: bool,
    pub stale: bool,
    pub hunks: u32,
    pub uncovered_hunks: u32,
    pub blocking_findings: u32,
    /// The person asked to approve.
    pub waiting_on: Option<PersonId>,
    pub issue: Option<IssueId>,
    pub run: Option<RunId>,
    pub cause: CauseId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct RedMain {
    pub cause: CauseId,
    pub by_change: ChangeId,
    pub issue: IssueId,
    pub fix: Option<ChangeId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct MainHealth {
    pub commit: u64,
    pub red: Option<RedMain>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct IssueView {
    pub id: IssueId,
    pub repo: RepoId,
    pub claim: Option<(AgentId, u64)>,
    pub blocked: bool,
    pub checks: bool,
    /// Open, unblocked and unclaimed.
    pub ready: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct AlertView {
    pub id: AlertId,
    pub repo: RepoId,
    pub cause: CauseId,
    pub fixing: Option<ChangeId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct BillingView {
    pub plan: Plan,
    pub spent_millicents: u64,
    pub reserved_millicents: u64,
    pub limit_millicents: Option<u64>,
    pub running: u32,
    pub waiting: usize,
    pub at_limit: bool,
}

/// What a surface asks a forge.
pub trait Forge {
    fn universe(&self) -> &Universe;
    fn now_ms(&self) -> u64;
    fn open_changes(&self, repo: RepoId) -> Vec<ChangeView>;
    fn change(&self, change: ChangeId) -> Option<ChangeView>;
    /// Runs, newest first, live and recent.
    fn runs(&self, repo: RepoId, limit: usize) -> Vec<RunSummary>;
    fn run(&self, repo: RepoId, run: RunId) -> Option<RunSummary>;
    /// A finished job's log.
    fn log(&self, repo: RepoId, job: JobId) -> Option<String>;
    fn merge_queue(&self, repo: RepoId) -> Vec<ChangeId>;
    fn main_health(&self, repo: RepoId) -> Option<MainHealth>;
    fn issues(&self, repo: RepoId) -> Vec<IssueView>;
    fn alerts(&self, repo: RepoId) -> Vec<AlertView>;
    /// Newest first.
    fn inbox(&self, person: PersonId, limit: usize) -> Vec<InboxEntry>;
    fn billing(&self, tenant: TenantId) -> Option<BillingView>;
    /// Runs a change's pipeline again on its newest patchset.
    fn rerun(&mut self, change: ChangeId) -> bool;
    fn cancel(&mut self, run: RunId) -> bool;
}

impl Forge for Simulation {
    fn universe(&self) -> &Universe {
        Simulation::universe(self)
    }
    fn now_ms(&self) -> u64 {
        Simulation::now_ms(self)
    }
    fn open_changes(&self, repo: RepoId) -> Vec<ChangeView> {
        self.open_changes_of(repo)
    }
    fn change(&self, change: ChangeId) -> Option<ChangeView> {
        self.change_view(change)
    }
    fn runs(&self, repo: RepoId, limit: usize) -> Vec<RunSummary> {
        let mut runs = self.runs_of(repo);
        runs.truncate(limit);
        runs
    }
    fn run(&self, repo: RepoId, run: RunId) -> Option<RunSummary> {
        self.runs_of(repo).into_iter().find(|r| r.id == run)
    }
    fn log(&self, repo: RepoId, job: JobId) -> Option<String> {
        let run = self.runs_of(repo).into_iter().find(|r| r.jobs.iter().any(|j| j.id == job))?;
        let j = run.jobs.iter().find(|j| j.id == job)?;
        let outcome = j.outcome?;
        let mut log = format!("== {} (run {}, change #{}) ==\n", j.name, run.id.0, run.change.0);
        if let Some(from) = j.reused_from {
            log.push_str(&format!("reused: the inputs match run {}'s, which passed\n", from.0));
            return Some(log);
        }
        log.push_str(&format!("$ cargo {}\n   Compiling {} crates\n", j.name, 1 + job.0 % 40));
        match outcome {
            Outcome::Passed => log.push_str("ok\n"),
            Outcome::Failed(f) => {
                log.push_str(&format!("{}\nwhose: {}{}\n", f.excerpt, f.whose, if f.on_main { ", fails on main too" } else { "" }));
            }
            Outcome::Flaky { test } => log.push_str(&format!("test {test} FAILED; it passed on the same inputs before: flaky\n")),
            Outcome::Canceled => log.push_str("canceled\n"),
        }
        log.push_str(&format!("finished in {}s, {} millicents\n", j.seconds, j.cost_millicents));
        Some(log)
    }
    fn merge_queue(&self, repo: RepoId) -> Vec<ChangeId> {
        self.queue_of(repo)
    }
    fn main_health(&self, repo: RepoId) -> Option<MainHealth> {
        self.main_of(repo)
    }
    fn issues(&self, repo: RepoId) -> Vec<IssueView> {
        self.issues_of(repo)
    }
    fn alerts(&self, repo: RepoId) -> Vec<AlertView> {
        self.alerts_of(repo)
    }
    fn inbox(&self, person: PersonId, limit: usize) -> Vec<InboxEntry> {
        self.inbox_of(person, limit)
    }
    fn billing(&self, tenant: TenantId) -> Option<BillingView> {
        self.billing_of(tenant)
    }
    fn rerun(&mut self, change: ChangeId) -> bool {
        Simulation::rerun(self, change)
    }
    fn cancel(&mut self, run: RunId) -> bool {
        Simulation::cancel(self, run)
    }
}

/// One simulation shared between threads, caught up with a clock before every question.
pub struct Twin {
    paced: Mutex<Paced>,
}

impl Twin {
    /// `speed` simulated seconds pass per second of `clock`.
    pub fn new(sim: Simulation, clock: SharedClock, speed: f64) -> Twin {
        Twin { paced: Mutex::new(Paced::new(sim, clock, speed)) }
    }

    /// Runs the simulation up to the clock's time, handing each event to `sink`; returns how many.
    pub fn catch_up(&self, sink: &mut dyn FnMut(&Event)) -> usize {
        let mut paced = lock(&self.paced);
        let mut n = 0;
        while let Some(e) = paced.due() {
            sink(&e);
            n += 1;
        }
        n
    }

    /// Asks the simulation something, once it has caught up.
    pub fn with<R>(&self, f: impl FnOnce(&mut Simulation) -> R) -> R {
        self.catch_up(&mut |_| {});
        f(lock(&self.paced).sim_mut())
    }
}

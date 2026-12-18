//! The digital twin in motion: an event stream from a seeded universe.
//!
//! Things start on their own at the configured rate (a change opened, an issue claimed, an advisory
//! published) in a power-law choice of the active repositories, and each brings what follows from it
//! through a timed queue: runs and their jobs, reviews, the merge queue, main going red and
//! recovering, leases lapsing, limits reached and raised. Live state is bounded by the active
//! repositories and the per-repository caps, never by how many events have gone by.

use crate::config::{Plan, Profile, Rates};
use crate::event::{
    AdvisoryId, AlertId, AlertKind, Basis, BurstKind, CauseId, CauseKind, ChangeId, Closure, Decision, Event, EventKind, Failure, Fixes,
    InboxId, InboxKind, IssueId, JobId, Need, Outcome, ReportId, RequestId, RunId, Scope, Severity, Subject, Terminal, Truth, Verdict,
    Wait,
};
use crate::hash::{h, tag, whole};
use crate::names;
use crate::status::BlockKind;
use crate::universe::{
    Actor, AgentId, OutsiderId, PersonId, RepoId, Repository, Role, Tenant, TenantId, Universe, grant_limit_with, operator_with, role_with,
    utc_offset_with,
};
use mek_core::clock::Fake;
use mek_core::random::{Pcg32, Random};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};
use std::time::Duration;

const MINUTE: u64 = 60_000;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
/// Billing months are 30 simulated days from the start.
const MONTH: u64 = 30 * DAY;
/// How long a claim lasts without a push or an update.
pub const LEASE_MS: u64 = 4 * HOUR;
const RECENT_RUNS: usize = 32;
const MAX_ALERTS: usize = 32;
const MAX_TERMINALS: u32 = 3;

#[derive(Clone, Copy, Debug, Default)]
struct Spend {
    limit: Option<u64>,
    spent: u64,
    reserved: u64,
    near: bool,
    reached: Option<CauseId>,
    /// An agent asked for a raise this time.
    asked: bool,
}

impl Spend {
    fn fits(&self, add: u64) -> bool {
        self.limit.is_none_or(|l| self.spent.saturating_add(self.reserved).saturating_add(add) <= l)
    }
}

struct TenantState {
    t: Tenant,
    spend: Spend,
    running: u32,
    waiting: VecDeque<JobId>,
    incident: Option<(u64, CauseId)>,
    billing_admin: PersonId,
    /// Repositories and grants with a spend of their own this month.
    scoped: BTreeSet<Scope>,
}

struct Red {
    cause: CauseId,
    by: ChangeId,
    issue: IssueId,
    fixer: Option<ChangeId>,
}

#[derive(Clone, Copy)]
struct Burst {
    kind: BurstKind,
    until: u64,
    cause: CauseId,
}

struct RepoState {
    r: Repository,
    main: u64,
    red: Option<Red>,
    queue: VecDeque<ChangeId>,
    ticking: bool,
    open: Vec<ChangeId>,
    issues: Vec<IssueId>,
    alerts: Vec<AlertId>,
    recent: VecDeque<RunSummary>,
    flaky_named: u64,
    burst: Option<Burst>,
    spend: Spend,
    releases: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FState {
    Open,
    Disputed,
    Upheld,
    Resolved,
}

#[derive(Clone, Copy, Debug)]
struct Finding {
    id: u32,
    blocking: bool,
    state: FState,
}

struct ChangeState {
    repo: RepoId,
    tenant: u32,
    author: Actor,
    person: PersonId,
    cause: CauseId,
    below: Option<ChangeId>,
    fork: bool,
    all: u64,
    policy: Option<&'static str>,
    policy_mask: u64,
    docs_only: bool,
    issue: Option<IssueId>,
    fixes: Fixes,
    patchset: u16,
    approvals: Vec<(Actor, u64)>,
    findings: Vec<Finding>,
    verdict: Option<Verdict>,
    run: Option<RunId>,
    queued: Option<Basis>,
    last_activity: u64,
    stale: bool,
    asked: Option<PersonId>,
    /// The cause its last red came from, when that isn't the change itself.
    red_cause: Option<CauseId>,
}

struct RunState {
    repo: RepoId,
    tenant: u32,
    change: ChangeId,
    patchset: u16,
    pending: u16,
    failure: Option<CauseId>,
    canceled: bool,
    summary: RunSummary,
}

struct JobState {
    run: RunId,
    repo: RepoId,
    tenant: u32,
    name: &'static str,
    seconds: u32,
    rate: u64,
    reserve: u64,
    grant: Option<AgentId>,
    fork: bool,
    started: bool,
    /// It runs a fix for a red main, so main's failure isn't its own.
    fixes_main: bool,
}

struct IssueState {
    repo: RepoId,
    tenant: u32,
    checks: bool,
    claim: Option<(AgentId, u64)>,
    blocked_by: Option<IssueId>,
    cause: CauseId,
    person: PersonId,
}

struct AlertState {
    repo: RepoId,
    tenant: u32,
    cause: CauseId,
    person: PersonId,
    fixing: Option<ChangeId>,
}

struct CauseState {
    refs: u32,
    tenant: u32,
    person: Option<PersonId>,
}

/// A job as the run list shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct JobSummary {
    pub id: JobId,
    pub name: &'static str,
    pub outcome: Option<Outcome>,
    pub seconds: u32,
    pub reused_from: Option<RunId>,
    pub deferred: bool,
    pub waiting: Option<Wait>,
    pub cost_millicents: u64,
}

/// A run as the run list shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunSummary {
    pub id: RunId,
    pub repo: RepoId,
    pub change: ChangeId,
    pub patchset: u16,
    pub verdict: Option<Verdict>,
    pub started_ms: u64,
    pub finished_ms: Option<u64>,
    pub jobs: Vec<JobSummary>,
}

/// An item of a person's inbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct InboxEntry {
    pub item: InboxId,
    pub person: PersonId,
    pub kind: InboxKind,
    pub cause: CauseId,
    pub at_ms: u64,
    pub notify: bool,
    pub needed: Option<Need>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Action {
    JobDone(JobId),
    Review(ChangeId),
    HumanApprove(ChangeId, PersonId),
    Settle(ChangeId, u32),
    Push(ChangeId),
    QueueTick(RepoId),
    Stale(ChangeId),
    Lease(IssueId, u64),
    AgentWork(IssueId, AgentId),
    FixMain(RepoId, PersonId),
    RaiseDecision(u32, Scope),
    Rotate(AlertId),
    AlertFix(AlertId, AgentId),
    Accept(RepoId, RequestId, OutsiderId, CauseId),
    Embargo(RepoId, ReportId, CauseId),
    BurstEnd(RepoId),
    IncidentEnd(u32),
    MonthReset,
    Permission(AgentId, u32),
}

/// What can start on its own, in the order of [`Rates::weights`].
#[derive(Clone, Copy)]
enum Spontaneous {
    OpenChange,
    Push,
    Review,
    OpenIssue,
    ClaimIssue,
    StrangerRequest,
    SettingsChange,
    Security,
    PrivateReport,
    ReleaseDay,
    Incident,
    CveWave,
    FlakyBurst,
    AgentTerminal,
    OrgChurn,
}

const SPONTANEOUS: &[Spontaneous] = &[
    Spontaneous::OpenChange,
    Spontaneous::Push,
    Spontaneous::Review,
    Spontaneous::OpenIssue,
    Spontaneous::ClaimIssue,
    Spontaneous::StrangerRequest,
    Spontaneous::SettingsChange,
    Spontaneous::Security,
    Spontaneous::PrivateReport,
    Spontaneous::ReleaseDay,
    Spontaneous::Incident,
    Spontaneous::CveWave,
    Spontaneous::FlakyBurst,
    Spontaneous::AgentTerminal,
    Spontaneous::OrgChurn,
];

/// How much live state the simulation holds: bounded by the configuration, not by time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Footprint {
    pub scheduled: usize,
    pub repos: usize,
    pub tenants: usize,
    pub changes: usize,
    pub runs: usize,
    pub jobs: usize,
    pub issues: usize,
    pub alerts: usize,
    pub causes: usize,
    pub inbox: usize,
    pub terminals: usize,
    pub grants: usize,
}

impl Footprint {
    pub fn total(&self) -> usize {
        self.scheduled
            + self.repos
            + self.tenants
            + self.changes
            + self.runs
            + self.jobs
            + self.issues
            + self.alerts
            + self.causes
            + self.inbox
            + self.terminals
            + self.grants
    }
}

/// The simulation. An [`Iterator`] of [`Event`]s that never ends; take what you need.
pub struct Simulation {
    u: Universe,
    rates: Rates,
    cumulative: Vec<f64>,
    rng: Pcg32,
    clock: Fake,
    now: u64,
    seq: u64,
    next_id: u64,
    order: u64,
    out: VecDeque<Event>,
    heap: BinaryHeap<Reverse<(u64, u64, Action)>>,
    next_arrival: u64,
    per_ms: f64,
    active: Vec<RepoId>,
    hot: Vec<RepoId>,
    repos: BTreeMap<RepoId, RepoState>,
    tenants: BTreeMap<u32, TenantState>,
    grants: BTreeMap<AgentId, Spend>,
    changes: BTreeMap<ChangeId, ChangeState>,
    runs: BTreeMap<RunId, RunState>,
    jobs: BTreeMap<JobId, JobState>,
    issues: BTreeMap<IssueId, IssueState>,
    alerts: BTreeMap<AlertId, AlertState>,
    causes: BTreeMap<CauseId, CauseState>,
    terminals: BTreeMap<(AgentId, u32), (Terminal, Option<ChangeId>)>,
    inbox: VecDeque<InboxEntry>,
    inbox_window: usize,
    max_open_changes: usize,
    max_open_issues: usize,
}

impl Universe {
    /// Starts the simulation at the configured start time.
    pub fn simulate(self) -> Simulation {
        Simulation::new(self)
    }
}

impl Simulation {
    pub fn new(u: Universe) -> Simulation {
        let config = u.config().clone();
        let start = config.start_unix.saturating_mul(1000);
        let weights = config.rates.weights();
        let mut acc = 0.0;
        let cumulative = weights
            .iter()
            .map(|w| {
                acc += w;
                acc
            })
            .collect();
        let mut sim = Simulation {
            rng: Pcg32::seeded(h(config.seed, &[tag::SIM])),
            clock: Fake::at_unix(config.start_unix),
            now: start,
            seq: 0,
            next_id: 1,
            order: 0,
            out: VecDeque::new(),
            heap: BinaryHeap::new(),
            next_arrival: start,
            per_ms: config.volume.events_per_second / 1000.0,
            active: Vec::new(),
            hot: Vec::new(),
            repos: BTreeMap::new(),
            tenants: BTreeMap::new(),
            grants: BTreeMap::new(),
            changes: BTreeMap::new(),
            runs: BTreeMap::new(),
            jobs: BTreeMap::new(),
            issues: BTreeMap::new(),
            alerts: BTreeMap::new(),
            causes: BTreeMap::new(),
            terminals: BTreeMap::new(),
            inbox: VecDeque::new(),
            inbox_window: config.volume.inbox_window as usize,
            max_open_changes: config.volume.max_open_changes as usize,
            max_open_issues: config.volume.max_open_issues as usize,
            rates: config.rates.clone(),
            cumulative,
            u,
        };
        sim.active = sim.choose_active();
        sim.schedule(start.saturating_add(MONTH), Action::MonthReset);
        sim
    }

    pub fn universe(&self) -> &Universe {
        &self.u
    }

    /// Simulated time, which the simulation advances to each event's.
    pub fn clock(&self) -> &Fake {
        &self.clock
    }

    pub fn now_ms(&self) -> u64 {
        self.now
    }

    /// The repositories with live state, most active first.
    pub fn active(&self) -> &[RepoId] {
        &self.active
    }

    pub fn footprint(&self) -> Footprint {
        Footprint {
            scheduled: self.heap.len() + self.out.len(),
            repos: self.repos.len(),
            tenants: self.tenants.len(),
            changes: self.changes.len(),
            runs: self.runs.len(),
            jobs: self.jobs.len(),
            issues: self.issues.len(),
            alerts: self.alerts.len(),
            causes: self.causes.len(),
            inbox: self.inbox.len(),
            terminals: self.terminals.len(),
            grants: self.grants.len(),
        }
    }

    /// When the next event happens, without taking it.
    pub fn peek_at(&mut self) -> u64 {
        while self.out.is_empty() {
            self.step();
        }
        self.out.front().map_or(self.now, |e| e.at_ms)
    }

    /// Only the events that compete for one person's attention.
    pub fn for_person(self, person: PersonId) -> impl Iterator<Item = Event> {
        self.filter(move |e| e.truth.person == Some(person))
    }

    // ---- choosing ------------------------------------------------------------------------------

    fn choose_active(&mut self) -> Vec<RepoId> {
        let want = self.u.config().volume.active_repos as usize;
        let tenants = self.u.tenant_count();
        let mut prefix: Vec<u64> = Vec::new();
        if tenants <= 1_000_000 {
            let mut acc = 0u64;
            for t in self.u.tenants() {
                acc = acc.saturating_add(u64::from(t.repos));
                prefix.push(acc);
            }
        }
        let mut chosen = Vec::new();
        let mut seen = BTreeSet::new();
        let seed = self.u.seed();
        let mut attempt = 0u64;
        while chosen.len() < want && attempt < (want as u64).saturating_mul(8) {
            let x = h(seed, &[tag::ACTIVE, attempt]);
            attempt += 1;
            let tenant = if let Some(total) = prefix.last().copied() {
                let at = x % total.max(1);
                u32::try_from(prefix.partition_point(|&p| p <= at)).unwrap_or(0)
            } else {
                u32::try_from(x % u64::from(tenants)).unwrap_or(0)
            };
            let Some(t) = self.u.tenant(TenantId(tenant)) else { continue };
            // Monorepos come first in a tenant and get chosen more.
            let y = crate::hash::splitmix(x);
            let n = if t.monorepos > 0 && crate::hash::unit(y) < 0.3 {
                crate::hash::range(y, 0, t.monorepos - 1)
            } else {
                crate::hash::range(y >> 7, 0, t.repos - 1)
            };
            let repo = RepoId { tenant, n };
            if seen.insert(repo) {
                chosen.push(repo);
            }
        }
        chosen
    }

    fn chance(&mut self, p: f64) -> bool {
        self.rng.next_f64() < p
    }

    fn between(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.rng.below(hi.saturating_sub(lo).saturating_add(1))
    }

    fn one_of<T: Copy>(&mut self, items: &[T]) -> Option<T> {
        if items.is_empty() {
            None
        } else {
            let i = usize::try_from(self.rng.below(items.len() as u64)).unwrap_or(0);
            items.get(i).copied()
        }
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn schedule(&mut self, at: u64, action: Action) {
        self.order += 1;
        self.heap.push(Reverse((at.max(self.now), self.order, action)));
    }

    fn after(&mut self, lo: u64, hi: u64, action: Action) {
        let at = self.now + self.between(lo, hi);
        self.schedule(at, action);
    }

    // ---- state ---------------------------------------------------------------------------------

    fn tenant_state(&mut self, tenant: u32) -> &mut TenantState {
        let u = &self.u;
        self.tenants.entry(tenant).or_insert_with(|| {
            let t = u.tenant(TenantId(tenant)).unwrap_or_else(|| unreachable!("active repositories belong to tenants"));
            let billing_admin = PersonId { tenant, n: u32::from(t.people > 1) };
            TenantState {
                spend: Spend { limit: t.plan.limit_millicents, ..Spend::default() },
                t,
                running: 0,
                waiting: VecDeque::new(),
                incident: None,
                billing_admin,
                scoped: BTreeSet::new(),
            }
        })
    }

    fn ensure_repo(&mut self, repo: RepoId) {
        if self.repos.contains_key(&repo) {
            return;
        }
        self.tenant_state(repo.tenant);
        let r = self.u.repository(repo).unwrap_or_else(|| unreachable!("active repositories exist"));
        let spend = Spend { limit: r.limit_millicents, ..Spend::default() };
        let main = r.history.saturating_sub(1);
        self.repos.insert(
            repo,
            RepoState {
                r,
                main,
                red: None,
                queue: VecDeque::new(),
                ticking: false,
                open: Vec::new(),
                issues: Vec::new(),
                alerts: Vec::new(),
                recent: VecDeque::new(),
                flaky_named: 0,
                burst: None,
                spend,
                releases: 0,
            },
        );
    }

    fn repo(&self, repo: RepoId) -> &RepoState {
        self.repos.get(&repo).unwrap_or_else(|| unreachable!("repository state exists once touched"))
    }

    fn repo_mut(&mut self, repo: RepoId) -> &mut RepoState {
        self.repos.get_mut(&repo).unwrap_or_else(|| unreachable!("repository state exists once touched"))
    }

    fn profile(&self, tenant: u32) -> Profile {
        self.tenants.get(&tenant).map_or(Profile::Solo, |t| t.t.profile)
    }

    /// Whose attention an actor's work competes for.
    fn attention(&self, repo: RepoId, actor: Actor) -> PersonId {
        match actor {
            Actor::Person(p) => p,
            Actor::Agent(a) => operator_with(self.u.seed(), self.tenants.get(&a.tenant).map_or(1, |t| t.t.people), a),
            _ => self.repo(repo).r.owner(),
        }
    }

    fn local_hour_and_weekday(&self, p: PersonId, at: u64) -> (u64, u64) {
        let offset = i64::from(utc_offset_with(self.u.seed(), self.profile(p.tenant), p)) * 3_600_000;
        let local = u64::try_from(i64::try_from(at).unwrap_or(i64::MAX).saturating_add(offset)).unwrap_or(0);
        ((local / HOUR) % 24, (local / DAY + 3) % 7)
    }

    /// How likely a person is at work now: weekday hours, evenings, weekends and nights.
    fn activity(&self, p: PersonId) -> f64 {
        let (hour, weekday) = self.local_hour_and_weekday(p, self.now);
        let workday = weekday < 5;
        match hour {
            9..=17 if workday => 1.0,
            7..=8 | 18..=22 if workday => 0.3,
            9..=20 => 0.15,
            _ => 0.03,
        }
    }

    /// When a person next gets to something: their next working hour, then a while.
    fn person_time(&mut self, p: PersonId) -> u64 {
        let mut at = self.now;
        for _ in 0..96 {
            let (hour, weekday) = self.local_hour_and_weekday(p, at);
            if weekday < 5 && (9..=17).contains(&hour) {
                break;
            }
            at += HOUR;
        }
        at + self.between(5 * MINUTE, 90 * MINUTE)
    }

    /// Someone who works in a repository, if they're around; an agent covers for them otherwise.
    fn actor(&mut self, repo: RepoId) -> Option<Actor> {
        let share = self.tenants.get(&repo.tenant).map_or(0.5, |t| t.t.agent_share);
        let (people, agents) = {
            let r = &self.repo(repo).r;
            (r.people.clone(), r.agents.clone())
        };
        let agent = self.one_of(&agents);
        if let Some(a) = agent
            && self.chance(share)
        {
            return Some(Actor::Agent(a));
        }
        let p = self.one_of(&people)?;
        if self.chance(self.activity(p)) { Some(Actor::Person(p)) } else { agent.map(Actor::Agent) }
    }

    fn grant_of(&mut self, actor: Actor) -> Option<AgentId> {
        let Actor::Agent(a) = actor else { return None };
        if !self.grants.contains_key(&a) {
            let t = &self.tenants.get(&a.tenant)?.t;
            let limit = grant_limit_with(self.u.seed(), t, a)?;
            self.grants.insert(a, Spend { limit: Some(limit), ..Spend::default() });
            if let Some(ts) = self.tenants.get_mut(&a.tenant) {
                ts.scoped.insert(Scope::Grant(a));
            }
        }
        Some(a)
    }

    // ---- emitting ------------------------------------------------------------------------------

    fn emit(&mut self, tenant: u32, kind: EventKind, truth: Truth) {
        self.seq += 1;
        self.out.push_back(Event { seq: self.seq, at_ms: self.now, tenant: TenantId(tenant), kind, truth });
    }

    fn note(&mut self, tenant: u32, kind: EventKind, cause: CauseId, person: Option<PersonId>) {
        self.emit(tenant, kind, Truth { cause, person, needed: None });
    }

    fn fresh_cause(&mut self) -> CauseId {
        CauseId(self.id())
    }

    fn open_cause(&mut self, tenant: u32, kind: CauseKind, person: Option<PersonId>) -> CauseId {
        let cause = self.fresh_cause();
        self.causes.insert(cause, CauseState { refs: 0, tenant, person });
        self.note(tenant, EventKind::CauseOpened { cause, kind }, cause, person);
        cause
    }

    fn hold(&mut self, cause: CauseId) {
        if let Some(c) = self.causes.get_mut(&cause) {
            c.refs += 1;
        }
    }

    fn release(&mut self, cause: CauseId, by: Actor) {
        let Some(c) = self.causes.get_mut(&cause) else { return };
        c.refs = c.refs.saturating_sub(1);
        if c.refs == 0 {
            let (tenant, person) = (c.tenant, c.person);
            self.causes.remove(&cause);
            self.note(tenant, EventKind::CauseResolved { cause, by }, cause, person);
        }
    }

    fn inbox(&mut self, tenant: u32, person: PersonId, kind: InboxKind, subject: Subject, cause: CauseId, deadline: Option<u64>) {
        let needed = match (kind, deadline) {
            (InboxKind::NeedsYou(decision), Some(d)) => Some(Need { decision, deadline_ms: self.now + d }),
            _ => None,
        };
        let notify = matches!(kind, InboxKind::NeedsYou(d) if d.interrupts());
        let item = InboxId(self.id());
        self.emit(tenant, EventKind::InboxItem { item, person, kind, subject, notify }, Truth { cause, person: Some(person), needed });
        if self.inbox.len() >= self.inbox_window {
            self.inbox.pop_front();
        }
        self.inbox.push_back(InboxEntry { item, person, kind, cause, at_ms: self.now, notify, needed });
    }

    /// What an item about one change is about: its repository and itself, never its cause.
    fn about(&self, change: ChangeId) -> Subject {
        Subject { repo: self.changes.get(&change).map(|c| c.repo), change: Some(change) }
    }

    fn needs(&mut self, tenant: u32, person: PersonId, decision: Decision, subject: Subject, cause: CauseId, within: u64) {
        self.inbox(tenant, person, InboxKind::NeedsYou(decision), subject, cause, Some(within));
    }

    // ---- the loop ------------------------------------------------------------------------------

    fn advance_to(&mut self, at: u64) {
        if at > self.now {
            self.clock.advance(Duration::from_millis(at - self.now));
            self.now = at;
        }
    }

    fn step(&mut self) {
        let due = self.heap.peek().is_some_and(|Reverse((at, _, _))| *at <= self.next_arrival);
        if due {
            let Some(Reverse((at, _, action))) = self.heap.pop() else { return };
            self.advance_to(at);
            self.act(action);
        } else {
            self.advance_to(self.next_arrival);
            self.arrive();
            let u = self.rng.next_f64();
            let gap = -(1.0 - u).ln() / self.per_ms;
            self.next_arrival = self.now.saturating_add(whole(gap));
        }
    }

    fn arrive(&mut self) {
        let Some(repo) = self.pick_repo() else { return };
        self.ensure_repo(repo);
        let total = self.cumulative.last().copied().unwrap_or(0.0);
        let x = self.rng.next_f64() * total;
        let i = self.cumulative.partition_point(|&c| c <= x).min(SPONTANEOUS.len() - 1);
        match SPONTANEOUS[i] {
            Spontaneous::OpenChange => self.spontaneous_change(repo),
            Spontaneous::Push => self.spontaneous_push(repo),
            Spontaneous::Review => self.spontaneous_review(repo),
            Spontaneous::OpenIssue => self.open_issue(repo, None),
            Spontaneous::ClaimIssue => self.claim_issue(repo),
            Spontaneous::StrangerRequest => self.stranger_request(repo),
            Spontaneous::SettingsChange => self.settings_change(repo),
            Spontaneous::Security => self.security(repo),
            Spontaneous::PrivateReport => self.private_report(repo),
            Spontaneous::ReleaseDay => self.burst(repo, BurstKind::ReleaseDay),
            Spontaneous::Incident => self.incident(repo),
            Spontaneous::CveWave => self.cve_wave(repo),
            Spontaneous::FlakyBurst => self.burst(repo, BurstKind::FlakyBurst),
            Spontaneous::AgentTerminal => self.agent_terminal(repo),
            Spontaneous::OrgChurn => self.churn(repo),
        }
    }

    /// A power law over the active repositories; a bursting one draws more.
    fn pick_repo(&mut self) -> Option<RepoId> {
        if !self.hot.is_empty() && self.chance(0.4) {
            return self.one_of(&self.hot.clone());
        }
        if self.active.is_empty() {
            return None;
        }
        let u = self.rng.next_f64();
        let i = whole(u * u * self.active.len() as f64);
        self.active.get(usize::try_from(i).unwrap_or(0)).copied()
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::JobDone(job) => self.job_done(job),
            Action::Review(change) => self.review(change),
            Action::HumanApprove(change, person) => self.human_approve(change, person),
            Action::Settle(change, finding) => self.settle(change, finding),
            Action::Push(change) => self.push(change),
            Action::QueueTick(repo) => self.queue_tick(repo),
            Action::Stale(change) => self.stale_check(change),
            Action::Lease(issue, until) => self.lease_check(issue, until),
            Action::AgentWork(issue, agent) => self.agent_work(issue, agent),
            Action::FixMain(repo, person) => self.person_fixes_main(repo, person),
            Action::RaiseDecision(tenant, scope) => self.raise_decision(tenant, scope),
            Action::Rotate(alert) => self.resolve_alert(alert, None),
            Action::AlertFix(alert, agent) => self.alert_fix(alert, agent),
            Action::Accept(repo, request, from, cause) => self.accept(repo, request, from, cause),
            Action::Embargo(repo, report, cause) => self.embargo(repo, report, cause),
            Action::BurstEnd(repo) => self.burst_end(repo),
            Action::IncidentEnd(tenant) => self.incident_end(tenant),
            Action::MonthReset => self.month_reset(),
            Action::Permission(agent, session) => self.permission_answered(agent, session),
        }
    }

    // ---- changes -------------------------------------------------------------------------------

    fn spontaneous_change(&mut self, repo: RepoId) {
        let fork = {
            let rs = self.repo(repo);
            let t = &self.tenants[&repo.tenant].t;
            rs.r.public && t.outsiders > 0
        };
        let author = if fork && self.chance(self.rates.fork * 0.5) {
            let outsiders = self.tenants[&repo.tenant].t.outsiders;
            Actor::Outsider(OutsiderId { tenant: repo.tenant, n: u32::try_from(self.rng.below(u64::from(outsiders))).unwrap_or(0) })
        } else {
            let Some(a) = self.actor(repo) else { return };
            a
        };
        self.open_change(repo, author, None, Fixes::Nothing, None);
    }

    /// Opens a change. `cause` folds it into an existing cause (a red main, a CVE).
    fn open_change(
        &mut self,
        repo: RepoId,
        author: Actor,
        issue: Option<IssueId>,
        fixes: Fixes,
        cause: Option<CauseId>,
    ) -> Option<ChangeId> {
        if self.repo(repo).open.len() >= self.max_open_changes && !self.close_stale(repo) {
            return None;
        }
        let fork = matches!(author, Actor::Outsider(_));
        let below = if fixes == Fixes::Nothing && !fork && self.chance(self.rates.stack) {
            let candidates: Vec<ChangeId> = self
                .repo(repo)
                .open
                .iter()
                .copied()
                .filter(|c| self.changes.get(c).is_some_and(|s| s.author == author && s.queued.is_none()))
                .collect();
            self.one_of(&candidates)
        } else {
            None
        };
        let person = self.attention(repo, author);
        let change = ChangeId(self.id());
        let cause = match (cause, below.and_then(|b| self.changes.get(&b)).map(|b| b.cause)) {
            (Some(c), _) | (None, Some(c)) => c,
            (None, None) => self.open_cause(repo.tenant, CauseKind::Change { root: change }, Some(person)),
        };
        self.hold(cause);
        let hunks = u8::try_from(self.between(1, 40)).unwrap_or(1);
        let all = if hunks >= 64 { u64::MAX } else { (1u64 << hunks) - 1 };
        let policy_share = self.tenants[&repo.tenant].t.policy_share;
        let (policy, policy_mask) = if self.chance(policy_share) {
            let rule = self.one_of(names::POLICY_RULE);
            let k = self.between(1, u64::from(hunks).min(6));
            (rule, (1u64 << k) - 1)
        } else {
            (None, 0)
        };
        let docs_only = policy.is_none() && fixes == Fixes::Nothing && self.chance(self.rates.docs_only);
        let state = ChangeState {
            repo,
            tenant: repo.tenant,
            author,
            person,
            cause,
            below,
            fork,
            all,
            policy,
            policy_mask,
            docs_only,
            issue,
            fixes,
            patchset: 1,
            approvals: Vec::new(),
            findings: Vec::new(),
            verdict: None,
            run: None,
            queued: None,
            last_activity: self.now,
            stale: false,
            asked: None,
            red_cause: None,
        };
        self.changes.insert(change, state);
        self.repo_mut(repo).open.push(change);
        self.note(
            repo.tenant,
            EventKind::ChangeOpened { repo, change, author, below, fork, hunks, policy, policy_mask, docs_only, issue, fixes },
            cause,
            Some(person),
        );
        self.provenance(change, 1, hunks);
        self.start_run(change);
        self.after(5 * MINUTE, 60 * MINUTE, Action::Review(change));
        let stale = u64::from(self.repo(repo).r.policy.stale_days) * DAY;
        self.schedule(self.now + stale, Action::Stale(change));
        Some(change)
    }

    fn provenance(&mut self, change: ChangeId, patchset: u16, hunks: u8) {
        let Some(c) = self.changes.get(&change) else { return };
        let (tenant, cause, person, agent) = (c.tenant, c.cause, c.person, matches!(c.author, Actor::Agent(_)));
        let lines = u32::from(hunks) * u32::try_from(self.between(3, 30)).unwrap_or(3);
        let agent_lines = if agent { lines - lines * u32::try_from(self.between(0, 30)).unwrap_or(0) / 100 } else { 0 };
        self.note(
            tenant,
            EventKind::ProvenanceRecorded { change, patchset, agent_lines, unaccounted_lines: lines - agent_lines },
            cause,
            Some(person),
        );
    }

    /// An author pushes again to a change whose last run has finished: to answer a review, or to
    /// move on.
    fn spontaneous_push(&mut self, repo: RepoId) {
        let open: Vec<ChangeId> = self
            .repo(repo)
            .open
            .iter()
            .copied()
            .filter(|c| self.changes.get(c).is_some_and(|s| s.queued.is_none() && s.verdict.is_some()))
            .collect();
        if let Some(change) = self.one_of(&open) {
            self.push(change);
        }
    }

    fn push(&mut self, change: ChangeId) {
        let Some(c) = self.changes.get(&change) else { return };
        if c.queued.is_some() {
            return;
        }
        let hunks = u8::try_from(c.all.count_ones()).unwrap_or(1);
        let changed = loop {
            let m = self.rng.next_u64() & c.all;
            if m != 0 {
                break m;
            }
        };
        let now = self.now;
        let c = self.changes.get_mut(&change).unwrap_or_else(|| unreachable!());
        c.patchset = c.patchset.saturating_add(1);
        for (_, mask) in &mut c.approvals {
            *mask &= !changed;
        }
        c.approvals.retain(|(_, m)| *m != 0);
        c.verdict = None;
        c.last_activity = now;
        c.stale = false;
        c.asked = None;
        let approved = c.approvals.iter().fold(0, |acc, (_, m)| acc | m);
        let addressed: Vec<u32> =
            c.findings.iter().filter(|f| f.blocking && matches!(f.state, FState::Open | FState::Upheld)).map(|f| f.id).collect();
        for f in &mut c.findings {
            if addressed.contains(&f.id) {
                f.state = FState::Resolved;
            }
        }
        let (repo, tenant, cause, person, author, patchset, issue) = (c.repo, c.tenant, c.cause, c.person, c.author, c.patchset, c.issue);
        self.note(tenant, EventKind::PatchsetPushed { repo, change, patchset, changed, approved }, cause, Some(person));
        for finding in addressed {
            self.note(tenant, EventKind::FindingSettled { change, finding, upheld: true, by: author }, cause, Some(person));
        }
        self.provenance(change, patchset, hunks);
        if let (Some(issue), Actor::Agent(agent)) = (issue, author) {
            self.renew(issue, agent);
        }
        self.start_run(change);
        self.after(5 * MINUTE, 45 * MINUTE, Action::Review(change));
    }

    fn renew(&mut self, issue: IssueId, agent: AgentId) {
        let now = self.now;
        let Some(i) = self.issues.get_mut(&issue) else { return };
        match i.claim {
            Some((holder, until)) if holder == agent && now < until => {
                let lease_until_ms = now + LEASE_MS;
                i.claim = Some((agent, lease_until_ms));
                let (tenant, cause, person) = (i.tenant, i.cause, i.person);
                self.note(tenant, EventKind::ClaimRenewed { issue, agent, lease_until_ms }, cause, Some(person));
                self.schedule(lease_until_ms, Action::Lease(issue, lease_until_ms));
            }
            _ => {}
        }
    }

    fn spontaneous_review(&mut self, repo: RepoId) {
        let open: Vec<ChangeId> = self.repo(repo).open.clone();
        if let Some(change) = self.one_of(&open) {
            self.review(change);
        }
    }

    /// Agents and review services cover what no rule matched; people are asked for the rest.
    fn review(&mut self, change: ChangeId) {
        let Some(c) = self.changes.get(&change) else { return };
        if c.queued.is_some() {
            return;
        }
        let (repo, tenant, cause, person, author, patchset, all, policy_mask) =
            (c.repo, c.tenant, c.cause, c.person, c.author, c.patchset, c.all, c.policy_mask);
        let unresolved = c.findings.iter().any(|f| f.blocking && f.state != FState::Resolved);
        let covered = c.approvals.iter().fold(0, |acc, (_, m)| acc | m);
        let agents: Vec<AgentId> = self.repo(repo).r.agents.iter().copied().filter(|a| Actor::Agent(*a) != author).collect();
        let reviewer = match self.one_of(&agents) {
            Some(a) if self.chance(0.7) => Actor::Agent(a),
            _ => Actor::Service(self.one_of(names::REVIEW_SERVICE).unwrap_or("coderabbit")),
        };
        let rest = all & !policy_mask;
        if rest & !covered != 0 || unresolved {
            if !unresolved && self.chance(self.rates.blocking_finding) {
                let finding = u32::try_from(self.changes[&change].findings.len()).unwrap_or(0);
                let text = self.one_of(names::FINDING).unwrap_or("");
                self.changes.get_mut(&change).unwrap_or_else(|| unreachable!()).findings.push(Finding {
                    id: finding,
                    blocking: true,
                    state: FState::Open,
                });
                self.note(tenant, EventKind::FindingRaised { change, finding, by: reviewer, blocking: true, text }, cause, Some(person));
                self.answer_finding(change, finding);
            } else if !unresolved {
                if self.chance(0.2) {
                    let finding = u32::try_from(self.changes[&change].findings.len()).unwrap_or(0);
                    let text = self.one_of(names::FINDING).unwrap_or("");
                    self.changes.get_mut(&change).unwrap_or_else(|| unreachable!()).findings.push(Finding {
                        id: finding,
                        blocking: false,
                        state: FState::Resolved,
                    });
                    self.note(
                        tenant,
                        EventKind::FindingRaised { change, finding, by: reviewer, blocking: false, text },
                        cause,
                        Some(person),
                    );
                }
                self.changes.get_mut(&change).unwrap_or_else(|| unreachable!()).approvals.push((reviewer, rest));
                self.note(tenant, EventKind::ReviewApproved { change, patchset, by: reviewer, mask: rest }, cause, Some(person));
            }
        }
        self.ask_people(change);
        self.try_ready(change);
    }

    /// People a rule asks for, one at a time, until enough have approved.
    fn ask_people(&mut self, change: ChangeId) {
        let Some(c) = self.changes.get(&change) else { return };
        if c.policy_mask == 0 || c.asked.is_some() {
            return;
        }
        let required = self.repo(c.repo).r.policy.required_approvers as usize;
        let approved: Vec<PersonId> = c
            .approvals
            .iter()
            .filter_map(|(a, m)| match a {
                Actor::Person(p) if m & c.policy_mask == c.policy_mask => Some(*p),
                _ => None,
            })
            .collect();
        if approved.len() >= required {
            return;
        }
        let (repo, tenant, cause, author, rule) = (c.repo, c.tenant, c.cause, c.author, c.policy);
        let people = self.repo(repo).r.people.clone();
        let mut candidates: Vec<PersonId> =
            people.iter().copied().filter(|p| !approved.contains(p) && Actor::Person(*p) != author).collect();
        if candidates.is_empty() {
            // Nobody else can approve: the author's own approval, made with their credential, counts.
            candidates = people.iter().copied().filter(|p| !approved.contains(p)).collect();
        }
        let Some(reviewer) = self.one_of(&candidates) else { return };
        self.changes.get_mut(&change).unwrap_or_else(|| unreachable!()).asked = Some(reviewer);
        self.note(tenant, EventKind::ReviewRequested { change, reviewer, rule }, cause, Some(reviewer));
        self.needs(tenant, reviewer, Decision::Approve, self.about(change), cause, DAY);
        let mut who = reviewer;
        if candidates.len() > 1 && self.chance(0.1) {
            let others: Vec<PersonId> = candidates.iter().copied().filter(|p| *p != reviewer).collect();
            if let Some(to) = self.one_of(&others) {
                self.note(tenant, EventKind::ReviewHandedOff { change, from: reviewer, to }, cause, Some(to));
                self.needs(tenant, to, Decision::Approve, self.about(change), cause, DAY);
                self.changes.get_mut(&change).unwrap_or_else(|| unreachable!()).asked = Some(to);
                who = to;
            }
        }
        let at = self.person_time(who);
        self.schedule(at, Action::HumanApprove(change, who));
    }

    fn human_approve(&mut self, change: ChangeId, person: PersonId) {
        let Some(c) = self.changes.get_mut(&change) else { return };
        if c.asked != Some(person) || c.queued.is_some() {
            return;
        }
        c.asked = None;
        let mask = c.all;
        c.approvals.push((Actor::Person(person), mask));
        let (tenant, cause, patchset, owner) = (c.tenant, c.cause, c.patchset, c.person);
        self.note(tenant, EventKind::ReviewApproved { change, patchset, by: Actor::Person(person), mask }, cause, Some(owner));
        self.ask_people(change);
        self.try_ready(change);
    }

    /// An agent fixes what a finding says, or disputes it and a person settles it.
    fn answer_finding(&mut self, change: ChangeId, finding: u32) {
        let c = &self.changes[&change];
        let (tenant, cause, person, author) = (c.tenant, c.cause, c.person, c.author);
        match author {
            Actor::Agent(_) if self.chance(self.rates.dispute) => {
                if let Some(f) = self.changes.get_mut(&change).and_then(|c| c.findings.iter_mut().find(|f| f.id == finding)) {
                    f.state = FState::Disputed;
                }
                self.note(tenant, EventKind::FindingDisputed { change, finding, by: author }, cause, Some(person));
                self.needs(tenant, person, Decision::SettleDispute, self.about(change), cause, 8 * HOUR);
                let at = self.person_time(person);
                self.schedule(at, Action::Settle(change, finding));
            }
            Actor::Agent(_) => self.after(10 * MINUTE, 40 * MINUTE, Action::Push(change)),
            Actor::Person(p) => {
                let at = self.person_time(p);
                self.schedule(at, Action::Push(change));
            }
            _ => self.after(HOUR, 3 * DAY, Action::Push(change)),
        }
    }

    fn settle(&mut self, change: ChangeId, finding: u32) {
        let upheld = self.chance(0.6);
        let Some(c) = self.changes.get_mut(&change) else { return };
        let Some(f) = c.findings.iter_mut().find(|f| f.id == finding && f.state == FState::Disputed) else { return };
        f.state = if upheld { FState::Upheld } else { FState::Resolved };
        let (tenant, cause, person) = (c.tenant, c.cause, c.person);
        self.note(tenant, EventKind::FindingSettled { change, finding, upheld, by: Actor::Person(person) }, cause, Some(person));
        if upheld {
            self.after(10 * MINUTE, 40 * MINUTE, Action::Push(change));
        } else {
            self.try_ready(change);
        }
    }

    /// Enters the merge queue when green (or red where a rule allows it), covered, settled and with
    /// everything below it landed.
    fn try_ready(&mut self, change: ChangeId) {
        let Some(c) = self.changes.get(&change) else { return };
        if c.queued.is_some() || c.below.is_some_and(|b| self.changes.contains_key(&b)) {
            return;
        }
        if c.findings.iter().any(|f| f.blocking && f.state != FState::Resolved) {
            return;
        }
        let covered = c.approvals.iter().fold(0, |acc, (_, m)| acc | m);
        if covered & c.all != c.all {
            return;
        }
        let r = &self.repo(c.repo).r;
        if c.policy_mask != 0 {
            let humans = c.approvals.iter().filter(|(a, m)| a.is_person() && m & c.policy_mask == c.policy_mask).count();
            if humans < r.policy.required_approvers as usize {
                return;
            }
        }
        let basis = match c.verdict {
            Some(Verdict::Green) => Basis::Green,
            Some(Verdict::Red) if c.docs_only && r.policy.allow_red_docs => Basis::Policy("docs-only"),
            _ => return,
        };
        let (repo, tenant, cause, person) = (c.repo, c.tenant, c.cause, c.person);
        self.changes.get_mut(&change).unwrap_or_else(|| unreachable!()).queued = Some(basis);
        let rs = self.repo_mut(repo);
        rs.queue.push_back(change);
        let tick = !rs.ticking;
        rs.ticking = true;
        self.note(tenant, EventKind::ChangeEnqueued { repo, change, basis }, cause, Some(person));
        if tick {
            self.after(MINUTE, 3 * MINUTE, Action::QueueTick(repo));
        }
    }

    /// Tests main plus what is ahead, a batch at a time; a failing batch is bisected.
    fn queue_tick(&mut self, repo: RepoId) {
        let len = self.repo(repo).queue.len();
        if len == 0 {
            self.repo_mut(repo).ticking = false;
            return;
        }
        let size = len.min(4);
        let batch: Vec<ChangeId> = self.repo(repo).queue.iter().take(size).copied().collect();
        if size > 1 && self.chance(self.rates.batch_fail) {
            let culprit = self.one_of(&batch).unwrap_or(batch[0]);
            self.repo_mut(repo).queue.retain(|c| *c != culprit);
            let c = self.changes.get_mut(&culprit).unwrap_or_else(|| unreachable!());
            c.queued = None;
            c.verdict = Some(Verdict::Red);
            c.red_cause = None;
            let (tenant, cause, person, patchset) = (c.tenant, c.cause, c.person, c.patchset);
            let batch = u8::try_from(size).unwrap_or(u8::MAX);
            self.note(tenant, EventKind::QueueBatchFailed { repo, batch, culprit }, cause, Some(person));
            self.note(tenant, EventKind::VerdictComputed { change: culprit, patchset, verdict: Verdict::Red }, cause, Some(person));
            self.on_red(culprit);
        } else {
            for change in batch {
                self.repo_mut(repo).queue.pop_front();
                self.merge(change);
            }
        }
        if self.repo(repo).queue.is_empty() {
            self.repo_mut(repo).ticking = false;
        } else {
            self.after(2 * MINUTE, 6 * MINUTE, Action::QueueTick(repo));
        }
    }

    fn merge(&mut self, change: ChangeId) {
        let Some(c) = self.changes.remove(&change) else { return };
        let basis = c.queued.unwrap_or(Basis::Green);
        let rs = self.repo_mut(c.repo);
        rs.open.retain(|x| *x != change);
        rs.main += 1;
        let commit = rs.main;
        let repo = c.repo;
        self.note(c.tenant, EventKind::ChangeMerged { repo, change, patchset: c.patchset, commit, basis }, c.cause, Some(c.person));
        if !c.author.is_person() {
            self.inbox(c.tenant, c.person, InboxKind::Merged, Subject { repo: Some(repo), change: Some(change) }, c.cause, None);
        }
        if let Some(issue) = c.issue
            && let Some(i) = self.issues.get(&issue)
        {
            let how =
                if i.checks && self.repo(repo).r.policy.close_on_checks { Closure::ChecksPassed(change) } else { Closure::Landed(change) };
            self.close_issue(issue, how, c.author);
        }
        match c.fixes {
            Fixes::Main => self.main_green(repo, change),
            Fixes::Alert(alert) => self.resolve_alert(alert, Some(change)),
            Fixes::Nothing => {}
        }
        if let Some(run) = c.run {
            self.cancel_run(run);
        }
        self.release(c.cause, c.author);
        let above: Vec<ChangeId> =
            self.repo(repo).open.iter().copied().filter(|x| self.changes.get(x).is_some_and(|s| s.below == Some(change))).collect();
        for a in above {
            self.try_ready(a);
        }
        let releasing = self.repo(repo).burst.is_some_and(|b| b.kind == BurstKind::ReleaseDay);
        let p = self.rates.main_break * if releasing { 3.0 } else { 1.0 };
        if self.repo(repo).red.is_none() && c.fixes != Fixes::Main && self.chance(p.min(1.0)) {
            self.main_red(repo, change, c.author);
        }
    }

    /// One merge turned main red: an issue, and an agent or a person on it. Every run that fails
    /// on main from now folds into this cause.
    fn main_red(&mut self, repo: RepoId, by: ChangeId, author: Actor) {
        let owner = self.repo(repo).r.owner();
        let cause = self.open_cause(repo.tenant, CauseKind::BadMerge { repo, change: by }, Some(owner));
        self.hold(cause);
        let issue = IssueId(self.id());
        let commit = self.repo(repo).main;
        self.note(
            repo.tenant,
            EventKind::IssueOpened {
                repo,
                issue,
                by: Actor::Mek,
                parent: None,
                blocked_by: None,
                milestone: None,
                checks: true,
                from_request: None,
                title: "main is red",
            },
            cause,
            Some(owner),
        );
        let agents = self.repo(repo).r.agents.clone();
        let fixer = if self.chance(self.rates.main_fix_by_agent) { self.one_of(&agents) } else { None };
        self.repo_mut(repo).red = Some(Red { cause, by, issue, fixer: None });
        self.note(repo.tenant, EventKind::MainRed { repo, commit, by_change: by, issue, fixing: fixer }, cause, Some(owner));
        let attention = self.attention(repo, author);
        let merge = Subject { repo: Some(repo), change: Some(by) };
        if let Some(agent) = fixer {
            self.inbox(repo.tenant, attention, InboxKind::HandledByAgents, merge, cause, None);
            let fix = self.open_change(repo, Actor::Agent(agent), None, Fixes::Main, Some(cause));
            self.repo_mut(repo).red.as_mut().unwrap_or_else(|| unreachable!()).fixer = fix;
            if fix.is_none() {
                self.needs(repo.tenant, owner, Decision::MainRed, merge, cause, HOUR);
                let at = self.person_time(owner);
                self.schedule(at, Action::FixMain(repo, owner));
            }
        } else {
            self.needs(repo.tenant, owner, Decision::MainRed, merge, cause, HOUR);
            let at = self.person_time(owner);
            self.schedule(at, Action::FixMain(repo, owner));
        }
    }

    fn person_fixes_main(&mut self, repo: RepoId, person: PersonId) {
        let Some(red) = self.repo(repo).red.as_ref() else { return };
        if red.fixer.is_some_and(|f| self.changes.contains_key(&f)) {
            return;
        }
        let cause = red.cause;
        let fix = self.open_change(repo, Actor::Person(person), None, Fixes::Main, Some(cause));
        if let Some(red) = self.repo_mut(repo).red.as_mut() {
            red.fixer = fix;
        }
        if fix.is_none() {
            self.after(HOUR, 2 * HOUR, Action::FixMain(repo, person));
        }
    }

    fn main_green(&mut self, repo: RepoId, by: ChangeId) {
        let Some(red) = self.repo_mut(repo).red.take() else { return };
        let commit = self.repo(repo).main;
        let owner = self.repo(repo).r.owner();
        self.note(repo.tenant, EventKind::MainGreen { repo, commit }, red.cause, Some(owner));
        self.note(repo.tenant, EventKind::IssueClosed { issue: red.issue, how: Closure::Recovered }, red.cause, Some(owner));
        // What main turned red runs again on the new main.
        let red_ones: Vec<ChangeId> = self
            .repo(repo)
            .open
            .iter()
            .copied()
            .filter(|c| self.changes.get(c).is_some_and(|s| s.red_cause == Some(red.cause) && s.queued.is_none() && *c != by))
            .collect();
        for change in red_ones {
            if let Some(c) = self.changes.get_mut(&change) {
                c.red_cause = None;
                c.verdict = None;
            }
            self.start_run(change);
        }
        self.release(red.cause, Actor::Mek);
    }

    fn stale_check(&mut self, change: ChangeId) {
        let Some(c) = self.changes.get(&change) else { return };
        let days = self.repo(c.repo).r.policy.stale_days;
        let idle = u64::from(days) * DAY;
        if c.queued.is_some() || self.now < c.last_activity + idle {
            let at = c.last_activity + idle;
            self.schedule(at.max(self.now + HOUR), Action::Stale(change));
            return;
        }
        let why = if c.below.is_some() {
            names::STALE_WHY[0]
        } else if c.verdict == Some(Verdict::Red) {
            names::STALE_WHY[1]
        } else {
            names::STALE_WHY[2]
        };
        let (repo, tenant, cause, person) = (c.repo, c.tenant, c.cause, c.person);
        let idle_days = u32::try_from((self.now - c.last_activity) / DAY).unwrap_or(u32::MAX);
        self.changes.get_mut(&change).unwrap_or_else(|| unreachable!()).stale = true;
        self.note(tenant, EventKind::ChangeStale { repo, change, idle_days, why }, cause, Some(person));
        self.inbox(tenant, person, InboxKind::Info, self.about(change), cause, None);
        self.schedule(self.now + idle, Action::Stale(change));
    }

    /// The owner closes stale changes in bulk; mek never closes one for them.
    fn close_stale(&mut self, repo: RepoId) -> bool {
        let stale: Vec<ChangeId> =
            self.repo(repo).open.iter().copied().filter(|c| self.changes.get(c).is_some_and(|s| s.stale && s.queued.is_none())).collect();
        if stale.is_empty() {
            return false;
        }
        let owner = Actor::Person(self.repo(repo).r.owner());
        for change in stale {
            self.close_change(change, owner);
        }
        true
    }

    fn close_change(&mut self, change: ChangeId, by: Actor) {
        let Some(c) = self.changes.remove(&change) else { return };
        self.repo_mut(c.repo).open.retain(|x| *x != change);
        if let Some(run) = c.run {
            self.cancel_run(run);
        }
        self.note(c.tenant, EventKind::ChangeClosed { repo: c.repo, change, by }, c.cause, Some(c.person));
        let above: Vec<ChangeId> =
            self.repo(c.repo).open.iter().copied().filter(|x| self.changes.get(x).is_some_and(|s| s.below == Some(change))).collect();
        for a in above {
            if let Some(s) = self.changes.get_mut(&a) {
                s.below = c.below;
                let (tenant, cause, person) = (s.tenant, s.cause, s.person);
                self.note(tenant, EventKind::Restacked { change: a, below: c.below }, cause, Some(person));
            }
            self.try_ready(a);
        }
        if let Fixes::Alert(alert) = c.fixes
            && let Some(a) = self.alerts.get_mut(&alert)
        {
            a.fixing = None;
            self.after(HOUR, DAY, Action::Rotate(alert));
        }
        if c.fixes == Fixes::Main
            && let Some(red) = self.repo_mut(c.repo).red.as_mut()
        {
            red.fixer = None;
            let owner = self.repo(c.repo).r.owner();
            self.after(HOUR, 2 * HOUR, Action::FixMain(c.repo, owner));
        }
        self.release(c.cause, by);
    }

    // ---- runs and jobs -------------------------------------------------------------------------

    fn start_run(&mut self, change: ChangeId) {
        let Some(c) = self.changes.get(&change) else { return };
        let (repo, tenant, patchset, fork, cause, person, author, previous) =
            (c.repo, c.tenant, c.patchset, c.fork, c.cause, c.person, c.author, c.run);
        let fixes_main = c.fixes == Fixes::Main;
        if let Some(old) = previous {
            self.cancel_run(old);
        }
        let run = RunId(self.id());
        let names: Vec<&'static str> = self.repo(repo).r.jobs.clone();
        let jobs = u8::try_from(names.len()).unwrap_or(u8::MAX);
        self.changes.get_mut(&change).unwrap_or_else(|| unreachable!()).run = Some(run);
        let summary =
            RunSummary { id: run, repo, change, patchset, verdict: None, started_ms: self.now, finished_ms: None, jobs: Vec::new() };
        self.runs
            .insert(run, RunState { repo, tenant, change, patchset, pending: u16::from(jobs), failure: None, canceled: false, summary });
        self.note(tenant, EventKind::RunStarted { repo, run, change, patchset, fork, jobs }, cause, Some(person));
        let grant = self.grant_of(author);
        let monorepo = self.repo(repo).r.monorepo;
        let rate = match self.tenants[&tenant].t.plan.name {
            n if n == Plan::FREE.name => 0,
            n if n == Plan::OSS.name => 8,
            n if n == Plan::TEAM.name => 15,
            _ => 25,
        };
        let reuse = if patchset > 1 { self.rates.reuse } else { self.rates.reuse * 0.5 };
        for name in names {
            let job = JobId(self.id());
            if let Some(from_run) = previous.filter(|_| self.chance(reuse)) {
                self.note(tenant, EventKind::JobReused { run, job, name, from_run }, cause, Some(person));
                if let Some(r) = self.runs.get_mut(&run) {
                    r.summary.jobs.push(JobSummary {
                        id: job,
                        name,
                        outcome: Some(Outcome::Passed),
                        seconds: 0,
                        reused_from: Some(from_run),
                        deferred: false,
                        waiting: None,
                        cost_millicents: 0,
                    });
                    r.pending -= 1;
                }
                continue;
            }
            let timeout: u32 = if monorepo { 1_800 } else { 600 };
            let seconds = u32::try_from(if monorepo { self.between(60, 900) } else { self.between(20, 240) }).unwrap_or(timeout);
            let reserve = u64::from(timeout) * rate;
            self.jobs.insert(job, JobState { run, repo, tenant, name, seconds, rate, reserve, grant, fork, started: false, fixes_main });
            if let Some(r) = self.runs.get_mut(&run) {
                r.summary.jobs.push(JobSummary {
                    id: job,
                    name,
                    outcome: None,
                    seconds: 0,
                    reused_from: None,
                    deferred: fork,
                    waiting: None,
                    cost_millicents: 0,
                });
            }
            if fork {
                self.note(tenant, EventKind::JobDeferred { run, job, name }, cause, Some(person));
                self.after(u64::from(seconds) * 1000, u64::from(seconds) * 1000 + 5 * MINUTE, Action::JobDone(job));
            } else if let Err(why) = self.try_start(job) {
                self.note(tenant, EventKind::JobWaiting { run, job, name, why }, cause, Some(person));
                self.set_waiting(job, Some(why));
                self.tenants.get_mut(&tenant).unwrap_or_else(|| unreachable!()).waiting.push_back(job);
                if let Wait::Limit(scope) = why {
                    self.limit_reached(tenant, scope, author);
                }
            }
        }
        if self.runs.get(&run).is_some_and(|r| r.pending == 0) {
            self.finish_run(run);
        }
    }

    fn set_waiting(&mut self, job: JobId, why: Option<Wait>) {
        let Some(j) = self.jobs.get(&job) else { return };
        if let Some(r) = self.runs.get_mut(&j.run)
            && let Some(s) = r.summary.jobs.iter_mut().find(|s| s.id == job)
        {
            s.waiting = why;
        }
    }

    fn spend_mut(&mut self, tenant: u32, scope: Scope) -> Option<&mut Spend> {
        match scope {
            Scope::Tenant => self.tenants.get_mut(&tenant).map(|t| &mut t.spend),
            Scope::Repo(r) => self.repos.get_mut(&r).map(|r| &mut r.spend),
            Scope::Grant(a) => self.grants.get_mut(&a),
        }
    }

    fn scopes(j: &JobState) -> [Scope; 3] {
        [Scope::Tenant, Scope::Repo(j.repo), j.grant.map_or(Scope::Tenant, Scope::Grant)]
    }

    /// Starts a job on a machine if the plan has one free and no limit would be passed: it reserves
    /// the job's most (its timeout's price) in every scope, so nothing is ever billed past a limit.
    fn try_start(&mut self, job: JobId) -> Result<(), Wait> {
        let j = self.jobs.get(&job).unwrap_or_else(|| unreachable!());
        let (tenant, reserve) = (j.tenant, j.reserve);
        let scopes = Self::scopes(j);
        let ts = &self.tenants[&tenant];
        if ts.running >= ts.t.plan.concurrency {
            return Err(Wait::Concurrency);
        }
        for scope in scopes {
            let fits = match scope {
                Scope::Tenant => ts.spend.fits(reserve),
                Scope::Repo(r) => self.repos.get(&r).is_none_or(|r| r.spend.fits(reserve)),
                Scope::Grant(a) => self.grants.get(&a).is_none_or(|g| g.fits(reserve)),
            };
            if !fits {
                return Err(Wait::Limit(scope));
            }
        }
        let mut seen = Vec::with_capacity(3);
        for scope in scopes {
            if !seen.contains(&scope) {
                seen.push(scope);
                if let Some(s) = self.spend_mut(tenant, scope)
                    && s.limit.is_some()
                {
                    s.reserved += reserve;
                }
            }
        }
        self.tenants.get_mut(&tenant).unwrap_or_else(|| unreachable!()).running += 1;
        let j = self.jobs.get_mut(&job).unwrap_or_else(|| unreachable!());
        j.started = true;
        let (run, repo, name, grant, seconds) = (j.run, j.repo, j.name, j.grant, j.seconds);
        let (cause, person) = self.run_truth(run);
        self.note(tenant, EventKind::JobStarted { repo, run, job, name, grant, reserve_millicents: reserve }, cause, person);
        self.set_waiting(job, None);
        self.schedule(self.now + u64::from(seconds) * 1000, Action::JobDone(job));
        Ok(())
    }

    fn run_truth(&self, run: RunId) -> (CauseId, Option<PersonId>) {
        self.runs.get(&run).and_then(|r| self.changes.get(&r.change)).map_or((CauseId(0), None), |c| (c.cause, Some(c.person)))
    }

    /// How a job ends: main's red, an incident, a flaky test, the change's own fault, or a pass.
    fn roll_outcome(&mut self, j: &JobState) -> (Outcome, Option<CauseId>) {
        let tests = matches!(j.name, "test" | "e2e" | "build");
        if tests
            && !j.fixes_main
            && let Some(red) = self.repos.get(&j.repo).and_then(|r| r.red.as_ref()).map(|r| r.cause)
            && self.chance(0.6)
        {
            let excerpt = self.one_of(names::FAILURE).map_or("", |f| f.0);
            return (Outcome::Failed(Failure { excerpt, whose: "main", on_main: true }), Some(red));
        }
        if let Some((until, cause)) = self.tenants.get(&j.tenant).and_then(|t| t.incident)
            && self.now < until
            && self.chance(0.3)
        {
            return (Outcome::Failed(Failure { excerpt: "connection reset by peer", whose: "mek", on_main: false }), Some(cause));
        }
        let flaky = self.repos.get(&j.repo).map_or(0, |r| r.r.flaky_tests.len());
        if flaky > 0 && matches!(j.name, "test" | "e2e") {
            let burst = self.repos.get(&j.repo).and_then(|r| r.burst).filter(|b| b.kind == BurstKind::FlakyBurst && self.now < b.until);
            let p = self.rates.flaky * if burst.is_some() { 15.0 } else { 1.0 };
            if self.chance(p.min(1.0)) {
                let test = u32::try_from(self.rng.below(flaky as u64)).unwrap_or(0);
                return (Outcome::Flaky { test }, burst.map(|b| b.cause));
            }
        }
        if self.chance(self.rates.ci_fail / j_count(self.repos.get(&j.repo)).max(1.0)) {
            let (excerpt, _, whose) = self.one_of(names::FAILURE).unwrap_or(("", "", "the change"));
            let whose = if whose == "main" { "the change" } else { whose };
            return (Outcome::Failed(Failure { excerpt, whose, on_main: false }), None);
        }
        (Outcome::Passed, None)
    }

    fn job_done(&mut self, job: JobId) {
        let Some(j) = self.jobs.remove(&job) else { return };
        let canceled = self.runs.get(&j.run).is_none_or(|r| r.canceled);
        let (outcome, outside_cause) = if canceled { (Outcome::Canceled, None) } else { self.roll_outcome(&j) };
        let (cause, person) = self.run_truth(j.run);
        let cause = outside_cause.unwrap_or(cause);
        let mut cost = 0;
        if j.started {
            cost = u64::from(j.seconds) * j.rate;
            let mut seen = Vec::with_capacity(3);
            for scope in Self::scopes(&j) {
                if seen.contains(&scope) {
                    continue;
                }
                seen.push(scope);
                if let Some(s) = self.spend_mut(j.tenant, scope)
                    && s.limit.is_some()
                {
                    s.reserved = s.reserved.saturating_sub(j.reserve);
                    s.spent += cost;
                }
            }
            if cost > 0 {
                self.note(j.tenant, EventKind::UsageMetered { repo: j.repo, job, grant: j.grant, millicents: cost }, cause, person);
            }
            self.tenants.get_mut(&j.tenant).unwrap_or_else(|| unreachable!()).running -= 1;
        }
        self.note(j.tenant, EventKind::JobFinished { run: j.run, job, name: j.name, outcome, seconds: j.seconds }, cause, person);
        if let Outcome::Flaky { test } = outcome {
            self.name_flaky(j.repo, test, cause, person);
        }
        if j.started {
            for scope in Self::scopes(&j) {
                self.check_near(j.tenant, scope);
            }
            self.drain(j.tenant);
        }
        if let Some(r) = self.runs.get_mut(&j.run) {
            if let Some(s) = r.summary.jobs.iter_mut().find(|s| s.id == job) {
                s.outcome = Some(outcome);
                s.seconds = j.seconds;
                s.cost_millicents = cost;
            }
            if !outcome.passed() && r.failure.is_none() {
                r.failure = Some(outside_cause.unwrap_or(CauseId(0)));
            }
            r.pending = r.pending.saturating_sub(1);
            if r.pending == 0 {
                self.finish_run(j.run);
            }
        }
    }

    fn name_flaky(&mut self, repo: RepoId, test: u32, cause: CauseId, person: Option<PersonId>) {
        let Some(rs) = self.repos.get_mut(&repo) else { return };
        let bit = 1u64 << (test % 64);
        if rs.flaky_named & bit != 0 {
            return;
        }
        rs.flaky_named |= bit;
        let owner = rs.r.people[usize::try_from(u64::from(test) % rs.r.people.len() as u64).unwrap_or(0)];
        self.note(repo.tenant, EventKind::FlakyTestNamed { repo, test, owner }, cause, person.or(Some(owner)));
    }

    fn finish_run(&mut self, run: RunId) {
        let Some(mut r) = self.runs.remove(&run) else { return };
        let verdict = if r.canceled {
            Verdict::Canceled
        } else if r.failure.is_some() {
            Verdict::Red
        } else {
            Verdict::Green
        };
        // The jobs still waiting for a machine leave the queue with the run.
        let waiting: Vec<JobId> = r.summary.jobs.iter().filter(|s| s.outcome.is_none()).map(|s| s.id).collect();
        for job in waiting {
            self.jobs.remove(&job);
        }
        if let Some(t) = self.tenants.get_mut(&r.tenant) {
            let jobs = &self.jobs;
            t.waiting.retain(|j| jobs.contains_key(j));
        }
        r.summary.verdict = Some(verdict);
        r.summary.finished_ms = Some(self.now);
        let (cause, person) = self.run_truth(run);
        let cause = r.failure.filter(|c| c.0 != 0).unwrap_or(cause);
        self.note(r.tenant, EventKind::RunFinished { run, verdict }, cause, person);
        let rs = self.repo_mut(r.repo);
        if rs.recent.len() >= RECENT_RUNS {
            rs.recent.pop_front();
        }
        rs.recent.push_back(r.summary);
        if verdict == Verdict::Canceled {
            return;
        }
        let Some(c) = self.changes.get_mut(&r.change) else { return };
        if c.patchset != r.patchset || c.run != Some(run) || c.queued.is_some() {
            return;
        }
        c.verdict = Some(verdict);
        c.red_cause = r.failure.filter(|f| f.0 != 0 && *f != c.cause);
        let (tenant, ccause, person) = (c.tenant, c.cause, c.person);
        let truth_cause = c.red_cause.unwrap_or(ccause);
        self.note(tenant, EventKind::VerdictComputed { change: r.change, patchset: r.patchset, verdict }, truth_cause, Some(person));
        if verdict == Verdict::Red {
            self.on_red(r.change);
        }
        self.try_ready(r.change);
    }

    /// An agent fixes forward; a red that main or an incident caused waits for them to recover.
    fn on_red(&mut self, change: ChangeId) {
        let Some(c) = self.changes.get(&change) else { return };
        let (tenant, cause, person, author, red_cause) = (c.tenant, c.cause, c.person, c.author, c.red_cause);
        let repo = c.repo;
        if red_cause.is_some() && self.repo(repo).red.as_ref().map(|r| r.cause) == red_cause {
            return;
        }
        match author {
            Actor::Agent(_) if self.chance(self.rates.fix_forward) => {
                self.inbox(tenant, person, InboxKind::HandledByAgents, self.about(change), cause, None);
                self.after(10 * MINUTE, 60 * MINUTE, Action::Push(change));
            }
            Actor::Person(p) if self.chance(0.7) => {
                let at = self.person_time(p);
                self.schedule(at, Action::Push(change));
            }
            Actor::Outsider(_) if self.chance(0.4) => self.after(HOUR, 3 * DAY, Action::Push(change)),
            _ => {}
        }
    }

    /// Starts what waits, oldest first, while machines and limits allow.
    fn drain(&mut self, tenant: u32) {
        let waiting: Vec<JobId> = self.tenants.get(&tenant).map_or_default(|t| t.waiting.iter().copied().collect());
        let mut started = Vec::new();
        for job in waiting {
            if !self.jobs.contains_key(&job) {
                started.push(job);
                continue;
            }
            match self.try_start(job) {
                Ok(()) => started.push(job),
                Err(Wait::Concurrency) => break,
                Err(Wait::Limit(_)) => {}
            }
        }
        if let Some(t) = self.tenants.get_mut(&tenant) {
            t.waiting.retain(|j| !started.contains(j));
        }
    }

    fn check_near(&mut self, tenant: u32, scope: Scope) {
        let admin = self.tenants[&tenant].billing_admin;
        let Some(s) = self.spend_mut(tenant, scope) else { return };
        let Some(limit) = s.limit else { return };
        if s.near || s.spent.saturating_mul(10) < limit.saturating_mul(8) {
            return;
        }
        s.near = true;
        let cause = self.fresh_cause();
        self.note(tenant, EventKind::LimitNear { scope, percent: 80 }, cause, Some(admin));
        self.needs(tenant, admin, Decision::RaiseLimit, Subject::default(), cause, DAY);
    }

    /// New jobs wait; a billing admin hears of it, and an agent may ask for a raise, never make one.
    fn limit_reached(&mut self, tenant: u32, scope: Scope, requester: Actor) {
        let admin = self.tenants[&tenant].billing_admin;
        let Some(s) = self.spend_mut(tenant, scope) else { return };
        let (reached, asked) = (s.reached, s.asked);
        let cause = if let Some(cause) = reached {
            cause
        } else {
            let cause = self.open_cause(tenant, CauseKind::Limit { scope }, Some(admin));
            self.hold(cause);
            if let Some(s) = self.spend_mut(tenant, scope) {
                s.reached = Some(cause);
            }
            self.note(tenant, EventKind::LimitReached { scope }, cause, Some(admin));
            self.needs(tenant, admin, Decision::LimitReached, Subject::default(), cause, 4 * HOUR);
            cause
        };
        if let Actor::Agent(agent) = requester
            && !asked
            && self.chance(self.rates.raise_request)
        {
            if let Some(s) = self.spend_mut(tenant, scope) {
                s.asked = true;
            }
            self.note(tenant, EventKind::RaiseRequested { scope, by: agent }, cause, Some(admin));
            let at = self.person_time(admin);
            self.schedule(at, Action::RaiseDecision(tenant, scope));
        }
    }

    fn raise_decision(&mut self, tenant: u32, scope: Scope) {
        let admin = self.tenants[&tenant].billing_admin;
        let granted = self.chance(self.rates.raise_granted);
        let Some(s) = self.spend_mut(tenant, scope) else { return };
        let Some(cause) = s.reached else { return };
        if granted {
            let limit = s.limit.unwrap_or(0);
            let raised = limit.saturating_add(limit / 2).max(1);
            s.limit = Some(raised);
            s.reached = None;
            s.near = false;
            s.asked = false;
            self.note(tenant, EventKind::LimitRaised { scope, by: admin, limit_millicents: raised }, cause, Some(admin));
            self.release(cause, Actor::Person(admin));
            self.drain(tenant);
        } else {
            self.note(tenant, EventKind::RaiseDeclined { scope, by: admin }, cause, Some(admin));
        }
    }

    fn month_reset(&mut self) {
        let tenants: Vec<u32> = self.tenants.keys().copied().collect();
        for tenant in tenants {
            let admin = self.tenants[&tenant].billing_admin;
            let mut scopes: Vec<Scope> = vec![Scope::Tenant];
            scopes.extend(self.tenants[&tenant].scoped.iter().copied());
            scopes.extend(self.repos.keys().filter(|r| r.tenant == tenant).map(|r| Scope::Repo(*r)));
            let mut reached = Vec::new();
            for scope in scopes {
                if let Some(s) = self.spend_mut(tenant, scope) {
                    s.spent = 0;
                    s.near = false;
                    s.asked = false;
                    if let Some(c) = s.reached.take() {
                        reached.push(c);
                    }
                }
            }
            let cause = self.fresh_cause();
            self.note(tenant, EventKind::MonthReset, cause, Some(admin));
            for c in reached {
                self.release(c, Actor::Mek);
            }
            self.drain(tenant);
        }
        self.schedule(self.now + MONTH, Action::MonthReset);
    }

    // ---- issues --------------------------------------------------------------------------------

    fn open_issue(&mut self, repo: RepoId, from_request: Option<(RequestId, PersonId)>) {
        if self.repo(repo).issues.len() >= self.max_open_issues {
            let oldest = self.repo(repo).issues.iter().copied().find(|i| self.issues.get(i).is_some_and(|s| s.claim.is_none()));
            let owner = Actor::Person(self.repo(repo).r.owner());
            match oldest {
                Some(i) => self.close_issue(i, Closure::NotPlanned, owner),
                None => return,
            }
        }
        let by = match from_request {
            Some((_, p)) => Actor::Person(p),
            None => match self.actor(repo) {
                Some(a) => a,
                None => return,
            },
        };
        let person = self.attention(repo, by);
        let issue = IssueId(self.id());
        let cause = self.fresh_cause();
        let open = self.repo(repo).issues.clone();
        let parent = if self.chance(0.2) { self.one_of(&open) } else { None };
        let blocked_by = if self.chance(0.2) { self.one_of(&open).filter(|b| Some(*b) != parent) } else { None };
        let milestone = if self.chance(0.5) { u8::try_from(self.between(1, 6)).ok() } else { None };
        let checks = self.chance(0.5);
        let title = self.one_of(names::ISSUE).unwrap_or("");
        self.issues.insert(issue, IssueState { repo, tenant: repo.tenant, checks, claim: None, blocked_by, cause, person });
        self.repo_mut(repo).issues.push(issue);
        self.note(
            repo.tenant,
            EventKind::IssueOpened {
                repo,
                issue,
                by,
                parent,
                blocked_by,
                milestone,
                checks,
                from_request: from_request.map(|r| r.0),
                title,
            },
            cause,
            Some(person),
        );
    }

    /// An agent claims a ready issue: open, unblocked and unclaimed.
    fn claim_issue(&mut self, repo: RepoId) {
        let agents = self.repo(repo).r.agents.clone();
        let Some(agent) = self.one_of(&agents) else { return };
        let ready: Vec<IssueId> = self
            .repo(repo)
            .issues
            .iter()
            .copied()
            .filter(|i| self.issues.get(i).is_some_and(|s| s.claim.is_none() && s.blocked_by.is_none_or(|b| !self.issues.contains_key(&b))))
            .collect();
        let Some(issue) = self.one_of(&ready) else { return };
        let lease_until_ms = self.now + LEASE_MS;
        let i = self.issues.get_mut(&issue).unwrap_or_else(|| unreachable!());
        i.claim = Some((agent, lease_until_ms));
        let (tenant, cause, person) = (i.tenant, i.cause, i.person);
        self.note(tenant, EventKind::IssueClaimed { issue, agent, lease_until_ms }, cause, Some(person));
        self.schedule(lease_until_ms, Action::Lease(issue, lease_until_ms));
        if self.chance(self.rates.claim_followed) {
            self.after(5 * MINUTE, 3 * HOUR, Action::AgentWork(issue, agent));
        }
    }

    fn agent_work(&mut self, issue: IssueId, agent: AgentId) {
        let Some(i) = self.issues.get(&issue) else { return };
        if !matches!(i.claim, Some((a, until)) if a == agent && self.now < until) {
            return;
        }
        let repo = i.repo;
        if self.open_change(repo, Actor::Agent(agent), Some(issue), Fixes::Nothing, None).is_some() {
            self.renew(issue, agent);
        }
    }

    /// A claim with no push or update by its deadline lapses, and the issue is ready again.
    fn lease_check(&mut self, issue: IssueId, until: u64) {
        let Some(i) = self.issues.get_mut(&issue) else { return };
        let Some((agent, lease)) = i.claim else { return };
        if lease != until {
            return;
        }
        i.claim = None;
        let (tenant, cause, person) = (i.tenant, i.cause, i.person);
        self.note(tenant, EventKind::ClaimExpired { issue, agent }, cause, Some(person));
    }

    fn close_issue(&mut self, issue: IssueId, how: Closure, by: Actor) {
        let Some(i) = self.issues.remove(&issue) else { return };
        self.repo_mut(i.repo).issues.retain(|x| *x != issue);
        let _ = by;
        self.note(i.tenant, EventKind::IssueClosed { issue, how }, i.cause, Some(i.person));
    }

    /// A stranger asks; a maintainer decides. Their words never reach an agent.
    fn stranger_request(&mut self, repo: RepoId) {
        let outsiders = self.tenants[&repo.tenant].t.outsiders;
        if outsiders == 0 || !self.repo(repo).r.public {
            return;
        }
        let from = OutsiderId { tenant: repo.tenant, n: u32::try_from(self.rng.below(u64::from(outsiders))).unwrap_or(0) };
        let request = RequestId(self.id());
        let owner = self.repo(repo).r.owner();
        let cause = self.open_cause(repo.tenant, CauseKind::Request { request }, Some(owner));
        self.hold(cause);
        self.note(repo.tenant, EventKind::RequestReceived { repo, request, from }, cause, Some(owner));
        self.needs(repo.tenant, owner, Decision::AcceptRequest, Subject { repo: Some(repo), change: None }, cause, 7 * DAY);
        let at = self.person_time(owner);
        self.schedule(at, Action::Accept(repo, request, from, cause));
    }

    fn accept(&mut self, repo: RepoId, request: RequestId, _from: OutsiderId, cause: CauseId) {
        let owner = self.repo(repo).r.owner();
        if self.chance(self.rates.accept_request) {
            self.open_issue(repo, Some((request, owner)));
        } else {
            self.note(repo.tenant, EventKind::RequestDeclined { request, by: owner }, cause, Some(owner));
        }
        self.release(cause, Actor::Person(owner));
    }

    // ---- security ------------------------------------------------------------------------------

    fn security(&mut self, repo: RepoId) {
        if self.repo(repo).alerts.len() >= MAX_ALERTS {
            return;
        }
        let roll = self.rng.next_f64();
        if roll < 0.2 {
            let Some(by) = self.actor(repo) else { return };
            let secret = self.one_of(names::SECRET_KIND).unwrap_or("");
            let line = u32::try_from(self.between(1, 400)).unwrap_or(1);
            let person = self.attention(repo, by);
            let alert = AlertId(self.id());
            let cause = self.open_cause(repo.tenant, CauseKind::Alert { alert }, Some(person));
            self.note(repo.tenant, EventKind::PushRefused { repo, by, secret, line }, cause, Some(person));
            self.raise_alert(repo, alert, AlertKind::Secret { secret }, cause, person);
            self.needs(repo.tenant, person, Decision::RotateSecret, Subject { repo: Some(repo), change: None }, cause, 30 * MINUTE);
            let at = self.person_time(person).min(self.now + 2 * HOUR);
            self.schedule(at, Action::Rotate(alert));
        } else if roll < 0.35 {
            let owner = self.repo(repo).r.owner();
            let what = self.one_of(names::DRIFT).unwrap_or("");
            let alert = AlertId(self.id());
            let cause = self.open_cause(repo.tenant, CauseKind::Alert { alert }, Some(owner));
            self.raise_alert(repo, alert, AlertKind::PolicyDrift { what }, cause, owner);
            self.inbox(repo.tenant, owner, InboxKind::Info, Subject { repo: Some(repo), change: None }, cause, None);
            self.after(HOUR, 3 * DAY, Action::Rotate(alert));
        } else {
            let advisory = AdvisoryId(self.id());
            let severity = self.one_of(&[Severity::Low, Severity::Medium, Severity::High, Severity::Critical]).unwrap_or(Severity::Low);
            let alert = AlertId(self.id());
            let owner = self.repo(repo).r.owner();
            let cause = self.open_cause(repo.tenant, CauseKind::Alert { alert }, Some(owner));
            self.dependency_alert(repo, alert, advisory, severity, cause);
        }
    }

    fn raise_alert(&mut self, repo: RepoId, alert: AlertId, kind: AlertKind, cause: CauseId, person: PersonId) {
        self.hold(cause);
        self.alerts.insert(alert, AlertState { repo, tenant: repo.tenant, cause, person, fixing: None });
        self.repo_mut(repo).alerts.push(alert);
        let interrupts = kind.interrupts();
        self.note(repo.tenant, EventKind::SecurityAlert { repo, alert, kind, interrupts }, cause, Some(person));
    }

    /// A vulnerable dependency: it interrupts when reachable or unmapped and severe; it may be
    /// delegated to an agent, whose fix goes through review like any change.
    fn dependency_alert(&mut self, repo: RepoId, alert: AlertId, advisory: AdvisoryId, severity: Severity, cause: CauseId) {
        let owner = self.repo(repo).r.owner();
        let reachable = self.chance(self.rates.reachable);
        let mapped = self.chance(0.7);
        let kind = AlertKind::Dependency { advisory, severity, reachable, mapped };
        self.raise_alert(repo, alert, kind, cause, owner);
        if kind.interrupts() {
            self.needs(repo.tenant, owner, Decision::FixAlert, Subject { repo: Some(repo), change: None }, cause, DAY);
        } else {
            self.inbox(repo.tenant, owner, InboxKind::Info, Subject { repo: Some(repo), change: None }, cause, None);
        }
        let agents = self.repo(repo).r.agents.clone();
        if let Some(agent) = self.one_of(&agents)
            && self.chance(self.rates.delegate)
        {
            self.note(repo.tenant, EventKind::AlertDelegated { alert, agent, by: owner }, cause, Some(owner));
            self.inbox(repo.tenant, owner, InboxKind::Delegated, Subject { repo: Some(repo), change: None }, cause, None);
            self.after(10 * MINUTE, 2 * HOUR, Action::AlertFix(alert, agent));
        } else {
            self.after(DAY, 14 * DAY, Action::Rotate(alert));
        }
    }

    fn alert_fix(&mut self, alert: AlertId, agent: AgentId) {
        let Some(a) = self.alerts.get(&alert) else { return };
        let (repo, cause) = (a.repo, a.cause);
        let fix = self.open_change(repo, Actor::Agent(agent), None, Fixes::Alert(alert), Some(cause));
        match fix {
            Some(c) => {
                if let Some(a) = self.alerts.get_mut(&alert) {
                    a.fixing = Some(c);
                }
            }
            None => self.after(DAY, 3 * DAY, Action::Rotate(alert)),
        }
    }

    fn resolve_alert(&mut self, alert: AlertId, change: Option<ChangeId>) {
        let Some(a) = self.alerts.get(&alert) else { return };
        if change.is_none() && a.fixing.is_some_and(|c| self.changes.contains_key(&c)) {
            return;
        }
        let Some(a) = self.alerts.remove(&alert) else { return };
        self.repo_mut(a.repo).alerts.retain(|x| *x != alert);
        self.note(a.tenant, EventKind::AlertResolved { alert, change }, a.cause, Some(a.person));
        self.release(a.cause, Actor::Person(a.person));
    }

    /// One advisory reaches every active repository that depends on the library, directly or
    /// through others: one cause, many alerts, many upgrade changes.
    fn cve_wave(&mut self, repo: RepoId) {
        let deps = self.repo(repo).r.deps.clone();
        let Some(library) = self.one_of(&deps) else { return };
        let advisory = AdvisoryId(self.id());
        let severity = if self.chance(0.5) { Severity::High } else { Severity::Critical };
        let cause = self.open_cause(library.tenant, CauseKind::Cve { advisory }, None);
        self.hold(cause);
        let summary = self.one_of(names::ADVISORY).unwrap_or("");
        self.note(library.tenant, EventKind::AdvisoryPublished { advisory, repo: library, severity, summary, report: None }, cause, None);
        let mut reached: BTreeSet<RepoId> = BTreeSet::new();
        reached.insert(library);
        let touched: Vec<RepoId> = self.repos.keys().copied().collect();
        for _ in 0..3 {
            for r in &touched {
                if !reached.contains(r) && self.repos[r].r.deps.iter().any(|d| reached.contains(d)) {
                    reached.insert(*r);
                }
            }
        }
        for r in reached.into_iter().filter(|r| *r != library).take(64) {
            if self.repo(r).alerts.len() >= MAX_ALERTS {
                continue;
            }
            let alert = AlertId(self.id());
            self.dependency_alert(r, alert, advisory, severity, cause);
        }
        self.release(cause, Actor::Mek);
    }

    fn private_report(&mut self, repo: RepoId) {
        let outsiders = self.tenants[&repo.tenant].t.outsiders;
        if outsiders == 0 || !self.repo(repo).r.public {
            return;
        }
        let from = OutsiderId { tenant: repo.tenant, n: u32::try_from(self.rng.below(u64::from(outsiders))).unwrap_or(0) };
        let report = ReportId(self.id());
        let owner = self.repo(repo).r.owner();
        let cause = self.open_cause(repo.tenant, CauseKind::Report { report }, Some(owner));
        self.hold(cause);
        self.note(repo.tenant, EventKind::PrivateReportOpened { repo, report, from }, cause, Some(owner));
        self.needs(repo.tenant, owner, Decision::TriageReport, Subject { repo: Some(repo), change: None }, cause, 3 * DAY);
        let at = self.person_time(owner) + self.between(DAY, 5 * DAY);
        self.schedule(at, Action::Embargo(repo, report, cause));
    }

    fn embargo(&mut self, repo: RepoId, report: ReportId, cause: CauseId) {
        let owner = self.repo(repo).r.owner();
        self.note(repo.tenant, EventKind::EmbargoedRun { report, passed: true }, cause, Some(owner));
        let advisory = AdvisoryId(self.id());
        self.note(
            repo.tenant,
            EventKind::AdvisoryPublished { advisory, repo, severity: Severity::High, summary: "reported privately", report: Some(report) },
            cause,
            Some(owner),
        );
        self.release(cause, Actor::Person(owner));
    }

    // ---- bursts --------------------------------------------------------------------------------

    fn burst(&mut self, repo: RepoId, kind: BurstKind) {
        if self.repo(repo).burst.is_some() || (kind == BurstKind::FlakyBurst && self.repo(repo).r.flaky_tests.is_empty()) {
            return;
        }
        let until = self.now + if kind == BurstKind::ReleaseDay { 6 * HOUR } else { 3 * HOUR };
        let owner = self.repo(repo).r.owner();
        let ck = if kind == BurstKind::ReleaseDay { CauseKind::ReleaseDay { repo } } else { CauseKind::FlakyBurst { repo } };
        let cause = self.open_cause(repo.tenant, ck, Some(owner));
        self.hold(cause);
        self.repo_mut(repo).burst = Some(Burst { kind, until, cause });
        self.hot.push(repo);
        self.note(repo.tenant, EventKind::BurstStarted { kind, repo, until_ms: until }, cause, Some(owner));
        self.schedule(until, Action::BurstEnd(repo));
    }

    fn burst_end(&mut self, repo: RepoId) {
        let Some(b) = self.repo_mut(repo).burst.take() else { return };
        self.hot.retain(|r| *r != repo);
        let owner = self.repo(repo).r.owner();
        if b.kind == BurstKind::ReleaseDay {
            let rs = self.repo_mut(repo);
            rs.releases += 1;
            let version = rs.releases;
            self.note(repo.tenant, EventKind::ReleaseTagged { repo, version }, b.cause, Some(owner));
        }
        self.note(repo.tenant, EventKind::BurstEnded { kind: b.kind, repo }, b.cause, Some(owner));
        self.release(b.cause, Actor::Mek);
    }

    fn incident(&mut self, repo: RepoId) {
        let tenant = repo.tenant;
        if self.tenants[&tenant].incident.is_some() {
            return;
        }
        let until = self.now + 2 * HOUR;
        let cause = self.open_cause(tenant, CauseKind::Incident, None);
        self.hold(cause);
        self.tenants.get_mut(&tenant).unwrap_or_else(|| unreachable!()).incident = Some((until, cause));
        self.note(tenant, EventKind::BurstStarted { kind: BurstKind::Incident, repo, until_ms: until }, cause, None);
        self.schedule(until, Action::IncidentEnd(tenant));
    }

    fn incident_end(&mut self, tenant: u32) {
        let Some((_, cause)) = self.tenants.get_mut(&tenant).and_then(|t| t.incident.take()) else { return };
        let repo = self.active.iter().copied().find(|r| r.tenant == tenant).unwrap_or(RepoId { tenant, n: 0 });
        self.note(tenant, EventKind::BurstEnded { kind: BurstKind::Incident, repo }, cause, None);
        self.release(cause, Actor::Mek);
    }

    // ---- people, settings, terminals -----------------------------------------------------------

    fn settings_change(&mut self, repo: RepoId) {
        let owner = self.repo(repo).r.owner();
        let Some((key, values)) = self.one_of(names::SETTING) else { return };
        let value = self.one_of(values).unwrap_or("");
        let scope = if self.chance(0.7) { Some(repo) } else { None };
        let cause = self.fresh_cause();
        self.note(repo.tenant, EventKind::SettingChanged { repo: scope, key, value, by: owner }, cause, Some(owner));
    }

    fn churn(&mut self, repo: RepoId) {
        let admin = PersonId { tenant: repo.tenant, n: 0 };
        let cause = self.fresh_cause();
        if self.chance(0.5) {
            let people = self.repo(repo).r.people.clone();
            let Some(person) = self.one_of(&people).filter(|p| p.n > 1) else { return };
            let role = match role_with(self.u.seed(), person) {
                Role::Write => Role::Maintain,
                _ => Role::Write,
            };
            self.note(repo.tenant, EventKind::RoleChanged { person, role, by: admin }, cause, Some(person));
        } else {
            let agents = self.repo(repo).r.agents.clone();
            let Some(agent) = self.one_of(&agents) else { return };
            let by = self.attention(repo, Actor::Agent(agent));
            self.note(repo.tenant, EventKind::GrantRenewed { agent, by }, cause, Some(by));
        }
    }

    /// An agent's terminal reports what it does; now and then it stops to ask its operator.
    fn agent_terminal(&mut self, repo: RepoId) {
        let agents = self.repo(repo).r.agents.clone();
        let Some(agent) = self.one_of(&agents) else { return };
        let session = u32::try_from(self.rng.below(u64::from(MAX_TERMINALS))).unwrap_or(0);
        let operator = self.attention(repo, Actor::Agent(agent));
        let cause = CauseId(h(self.u.seed(), &[tag::SIM, u64::from(agent.tenant), u64::from(agent.n), u64::from(session)]) | (1 << 63));
        let (state, change) = self.terminals.get(&(agent, session)).copied().unwrap_or((Terminal::Clear, None));
        let next = match state {
            Terminal::Clear => {
                let open: Vec<ChangeId> = self
                    .repo(repo)
                    .open
                    .iter()
                    .copied()
                    .filter(|c| self.changes.get(c).is_some_and(|s| s.author == Actor::Agent(agent)))
                    .collect();
                (Terminal::Working { progress: 0 }, self.one_of(&open))
            }
            Terminal::Working { progress } => {
                let progress = progress.saturating_add(u8::try_from(self.between(10, 40)).unwrap_or(10));
                if progress >= 100 {
                    (Terminal::Done, change)
                } else if self.chance(self.rates.permission_prompt) {
                    let kind = match self.rng.below(10) {
                        0 => BlockKind::Auth,
                        1..=3 => BlockKind::Question,
                        _ => BlockKind::Permission,
                    };
                    (Terminal::Blocked(kind), change)
                } else if self.chance(0.03) {
                    (Terminal::Error, change)
                } else {
                    (Terminal::Working { progress }, change)
                }
            }
            Terminal::Blocked(_) => return,
            Terminal::Idle | Terminal::Done | Terminal::Error => (Terminal::Clear, change),
        };
        self.set_terminal(agent, session, next.0, next.1, cause, operator);
        if let Terminal::Blocked(_) = next.0 {
            self.needs(agent.tenant, operator, Decision::AnswerAgent, Subject { repo: Some(repo), change: next.1 }, cause, 15 * MINUTE);
            let at = self.person_time(operator).min(self.now + 12 * HOUR);
            self.schedule(at, Action::Permission(agent, session));
        }
    }

    fn set_terminal(
        &mut self,
        agent: AgentId,
        session: u32,
        state: Terminal,
        change: Option<ChangeId>,
        cause: CauseId,
        operator: PersonId,
    ) {
        if state == Terminal::Clear {
            self.terminals.remove(&(agent, session));
        } else {
            self.terminals.insert((agent, session), (state, change));
        }
        self.note(agent.tenant, EventKind::Terminal { agent, session, state, change }, cause, Some(operator));
    }

    fn permission_answered(&mut self, agent: AgentId, session: u32) {
        let Some((Terminal::Blocked(_), change)) = self.terminals.get(&(agent, session)).copied() else { return };
        let people = self.tenants.get(&agent.tenant).map_or(1, |t| t.t.people);
        let operator = operator_with(self.u.seed(), people, agent);
        let cause = CauseId(h(self.u.seed(), &[tag::SIM, u64::from(agent.tenant), u64::from(agent.n), u64::from(session)]) | (1 << 63));
        self.set_terminal(agent, session, Terminal::Working { progress: 50 }, change, cause, operator);
    }

    // ---- queries (the seam to mek-cli and the app: see `forge`) ---------------------------------

    pub(crate) fn open_changes_of(&self, repo: RepoId) -> Vec<crate::forge::ChangeView> {
        self.repos.get(&repo).map_or_else(Vec::new, |rs| rs.open.iter().filter_map(|c| self.change_view(*c)).collect())
    }

    pub(crate) fn change_view(&self, change: ChangeId) -> Option<crate::forge::ChangeView> {
        let c = self.changes.get(&change)?;
        let covered = c.approvals.iter().fold(0, |acc, (_, m)| acc | m);
        Some(crate::forge::ChangeView {
            id: change,
            repo: c.repo,
            author: c.author,
            patchset: c.patchset,
            below: c.below,
            fork: c.fork,
            policy: c.policy,
            verdict: c.verdict,
            queued: c.queued.is_some(),
            stale: c.stale,
            hunks: c.all.count_ones(),
            uncovered_hunks: (c.all & !covered).count_ones(),
            blocking_findings: u32::try_from(c.findings.iter().filter(|f| f.blocking && f.state != FState::Resolved).count())
                .unwrap_or(u32::MAX),
            waiting_on: c.asked,
            issue: c.issue,
            run: c.run,
            cause: c.cause,
        })
    }

    pub(crate) fn runs_of(&self, repo: RepoId) -> Vec<RunSummary> {
        let mut runs: Vec<RunSummary> = self.runs.values().filter(|r| r.repo == repo).map(|r| r.summary.clone()).collect();
        if let Some(rs) = self.repos.get(&repo) {
            runs.extend(rs.recent.iter().cloned());
        }
        runs.sort_by_key(|r| Reverse(r.id));
        runs
    }

    pub(crate) fn queue_of(&self, repo: RepoId) -> Vec<ChangeId> {
        self.repos.get(&repo).map_or_else(Vec::new, |rs| rs.queue.iter().copied().collect())
    }

    pub(crate) fn main_of(&self, repo: RepoId) -> Option<crate::forge::MainHealth> {
        let rs = self.repos.get(&repo)?;
        Some(crate::forge::MainHealth {
            commit: rs.main,
            red: rs.red.as_ref().map(|r| crate::forge::RedMain { cause: r.cause, by_change: r.by, issue: r.issue, fix: r.fixer }),
        })
    }

    pub(crate) fn issues_of(&self, repo: RepoId) -> Vec<crate::forge::IssueView> {
        self.repos.get(&repo).map_or_else(Vec::new, |rs| {
            rs.issues
                .iter()
                .filter_map(|i| {
                    let s = self.issues.get(i)?;
                    let blocked = s.blocked_by.is_some_and(|b| self.issues.contains_key(&b));
                    Some(crate::forge::IssueView {
                        id: *i,
                        repo,
                        claim: s.claim,
                        blocked,
                        checks: s.checks,
                        ready: !blocked && s.claim.is_none(),
                    })
                })
                .collect()
        })
    }

    pub(crate) fn alerts_of(&self, repo: RepoId) -> Vec<crate::forge::AlertView> {
        self.repos.get(&repo).map_or_else(Vec::new, |rs| {
            rs.alerts
                .iter()
                .filter_map(|a| self.alerts.get(a).map(|s| crate::forge::AlertView { id: *a, repo, cause: s.cause, fixing: s.fixing }))
                .collect()
        })
    }

    pub(crate) fn inbox_of(&self, person: PersonId, limit: usize) -> Vec<InboxEntry> {
        self.inbox.iter().rev().filter(|e| e.person == person).take(limit).copied().collect()
    }

    pub(crate) fn billing_of(&self, tenant: TenantId) -> Option<crate::forge::BillingView> {
        let t = self.tenants.get(&tenant.0)?;
        Some(crate::forge::BillingView {
            plan: t.t.plan,
            spent_millicents: t.spend.spent,
            reserved_millicents: t.spend.reserved,
            limit_millicents: t.spend.limit,
            running: t.running,
            waiting: t.waiting.len(),
            at_limit: t.spend.reached.is_some(),
        })
    }

    pub(crate) fn rerun(&mut self, change: ChangeId) -> bool {
        if self.changes.get(&change).is_some_and(|c| c.queued.is_none()) {
            self.start_run(change);
            true
        } else {
            false
        }
    }

    pub(crate) fn cancel(&mut self, run: RunId) -> bool {
        let live = self.runs.contains_key(&run);
        self.cancel_run(run);
        live
    }

    /// Stops a run: jobs not yet on a machine leave the queue now, running ones finish as canceled.
    fn cancel_run(&mut self, run: RunId) {
        let Some(r) = self.runs.get_mut(&run) else { return };
        r.canceled = true;
        let tenant = r.tenant;
        let unstarted: Vec<JobId> = r
            .summary
            .jobs
            .iter()
            .filter(|s| s.outcome.is_none())
            .map(|s| s.id)
            .filter(|j| self.jobs.get(j).is_some_and(|j| !j.started && !j.fork))
            .collect();
        for job in &unstarted {
            self.jobs.remove(job);
            if let Some(s) = r.summary.jobs.iter_mut().find(|s| s.id == *job) {
                s.outcome = Some(Outcome::Canceled);
                s.waiting = None;
            }
        }
        r.pending = r.pending.saturating_sub(u16::try_from(unstarted.len()).unwrap_or(u16::MAX));
        let done = r.pending == 0;
        if let Some(t) = self.tenants.get_mut(&tenant) {
            t.waiting.retain(|j| !unstarted.contains(j));
        }
        if done {
            self.finish_run(run);
        }
    }
}

/// Jobs per run, so a run's chance of a failure of its own stays near `ci_fail` whatever its size.
fn j_count(rs: Option<&RepoState>) -> f64 {
    rs.map_or(1.0, |r| r.r.jobs.len() as f64)
}

impl Iterator for Simulation {
    type Item = Event;

    fn next(&mut self) -> Option<Event> {
        while self.out.is_empty() {
            self.step();
        }
        self.out.pop_front()
    }
}

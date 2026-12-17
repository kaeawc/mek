//! The rules mek promises, checked against an event stream from the outside: what a change needs
//! to merge, approvals that drop with their content, leases, limits, forks, alerts and
//! notifications. The simulation keeps them by construction; the monitor checks it does, from the
//! events alone and the universe they came from.

use crate::event::{Basis, ChangeId, Event, EventKind, InboxKind, IssueId, JobId, RunId, Scope, Verdict};
use crate::universe::{Actor, AgentId, RepoId, Repository, Tenant, TenantId, Universe, grant_limit_with, role_with};
use std::collections::{BTreeMap, BTreeSet};

/// A broken rule, at the event that broke it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("event {seq}: {what}")]
pub struct Violation {
    pub seq: u64,
    pub what: String,
}

struct Change {
    repo: RepoId,
    author: Actor,
    all: u64,
    policy_mask: u64,
    docs_only: bool,
    below: Option<ChangeId>,
    patchset: u16,
    approvals: Vec<(Actor, u64)>,
    verdict: Option<Verdict>,
    blocking: BTreeSet<u32>,
}

#[derive(Default)]
struct Spend {
    limit: Option<u64>,
    spent: u64,
    reserved: u64,
}

struct Job {
    tenant: u32,
    scopes: Vec<Scope>,
    reserve: u64,
}

/// Watches a stream and says which rule broke first.
pub struct Monitor<'u> {
    u: &'u Universe,
    last: Option<(u64, u64)>,
    changes: BTreeMap<ChangeId, Change>,
    merged: BTreeSet<ChangeId>,
    runs: BTreeMap<RunId, bool>,
    jobs: BTreeMap<JobId, Job>,
    spends: BTreeMap<(u32, Scope), Spend>,
    running: BTreeMap<u32, u32>,
    claims: BTreeMap<IssueId, (AgentId, u64)>,
    expiries: BTreeSet<(u64, IssueId)>,
    issues: BTreeSet<IssueId>,
    red: BTreeSet<RepoId>,
    tenants: BTreeMap<u32, Tenant>,
    repos: BTreeMap<RepoId, Repository>,
    /// Events checked so far.
    pub checked: u64,
}

impl<'u> Monitor<'u> {
    pub fn new(u: &'u Universe) -> Monitor<'u> {
        Monitor {
            u,
            last: None,
            changes: BTreeMap::new(),
            merged: BTreeSet::new(),
            runs: BTreeMap::new(),
            jobs: BTreeMap::new(),
            spends: BTreeMap::new(),
            running: BTreeMap::new(),
            claims: BTreeMap::new(),
            expiries: BTreeSet::new(),
            issues: BTreeSet::new(),
            red: BTreeSet::new(),
            tenants: BTreeMap::new(),
            repos: BTreeMap::new(),
            checked: 0,
        }
    }

    fn tenant(&mut self, t: u32) -> &Tenant {
        let u = self.u;
        self.tenants.entry(t).or_insert_with(|| u.tenant(TenantId(t)).unwrap_or_else(|| unreachable!("events name real tenants")))
    }

    fn repo(&mut self, r: RepoId) -> &Repository {
        let u = self.u;
        self.repos.entry(r).or_insert_with(|| u.repository(r).unwrap_or_else(|| unreachable!("events name real repositories")))
    }

    fn spend(&mut self, tenant: u32, scope: Scope) -> &mut Spend {
        if !self.spends.contains_key(&(tenant, scope)) {
            let limit = match scope {
                Scope::Tenant => self.tenant(tenant).plan.limit_millicents,
                Scope::Repo(r) => self.repo(r).limit_millicents,
                Scope::Grant(a) => {
                    let seed = self.u.seed();
                    grant_limit_with(seed, self.tenant(a.tenant), a)
                }
            };
            self.spends.insert((tenant, scope), Spend { limit, ..Spend::default() });
        }
        self.spends.get_mut(&(tenant, scope)).unwrap_or_else(|| unreachable!())
    }

    /// Checks one event against everything seen before it.
    #[expect(clippy::too_many_lines, reason = "one arm per kind of event a rule is about")]
    pub fn observe(&mut self, e: &Event) -> Result<(), Violation> {
        let fail = |what: String| Err(Violation { seq: e.seq, what });
        if let Some((at, seq)) = self.last
            && (e.at_ms < at || e.seq <= seq)
        {
            return fail(format!("time went back: {}ms after {at}ms", e.at_ms));
        }
        self.last = Some((e.at_ms, e.seq));
        self.checked += 1;
        while let Some(&(until, issue)) = self.expiries.first() {
            if until >= e.at_ms {
                break;
            }
            self.expiries.pop_first();
            if self.claims.get(&issue).is_some_and(|c| c.1 == until) {
                return fail(format!("issue {}'s claim outlived its lease", issue.0));
            }
        }
        let t = e.tenant.0;
        match e.kind {
            EventKind::ChangeOpened { repo, change, author, below, hunks, policy_mask, docs_only, .. } => {
                if hunks == 0 || hunks > 63 {
                    return fail(format!("#{} has {hunks} hunks", change.0));
                }
                let all = (1u64 << hunks) - 1;
                if policy_mask & !all != 0 {
                    return fail(format!("#{}: a rule matches hunks it doesn't have", change.0));
                }
                self.changes.insert(
                    change,
                    Change {
                        repo,
                        author,
                        all,
                        policy_mask,
                        docs_only,
                        below,
                        patchset: 1,
                        approvals: Vec::new(),
                        verdict: None,
                        blocking: BTreeSet::new(),
                    },
                );
            }
            EventKind::PatchsetPushed { change, patchset, changed, approved, .. } => {
                let Some(c) = self.changes.get_mut(&change) else { return fail(format!("a push to #{} that isn't open", change.0)) };
                if patchset != c.patchset + 1 {
                    return fail(format!("#{}: patchset {patchset} after {}", change.0, c.patchset));
                }
                c.patchset = patchset;
                c.verdict = None;
                for (_, m) in &mut c.approvals {
                    *m &= !changed;
                }
                c.approvals.retain(|(_, m)| *m != 0);
                let kept = c.approvals.iter().fold(0, |acc, (_, m)| acc | m);
                if kept != approved {
                    return fail(format!("#{}: approvals after a push cover {approved:b}, but unchanged hunks are {kept:b}", change.0));
                }
            }
            EventKind::Restacked { change, below } => {
                if let Some(c) = self.changes.get_mut(&change) {
                    c.below = below;
                }
            }
            EventKind::ReviewApproved { change, patchset, by, mask } => {
                let Some(c) = self.changes.get_mut(&change) else { return fail(format!("an approval of #{} that isn't open", change.0)) };
                if patchset != c.patchset || mask & !c.all != 0 || mask == 0 {
                    return fail(format!("#{}: an approval of patchset {patchset} or of hunks it lacks", change.0));
                }
                c.approvals.push((by, mask));
            }
            EventKind::FindingRaised { change, finding, blocking, .. } => {
                if blocking && let Some(c) = self.changes.get_mut(&change) {
                    c.blocking.insert(finding);
                }
            }
            EventKind::FindingSettled { change, finding, upheld, by } => {
                if let Some(c) = self.changes.get_mut(&change)
                    && (!upheld || by == c.author)
                {
                    c.blocking.remove(&finding);
                }
            }
            EventKind::VerdictComputed { change, patchset, verdict } => {
                if let Some(c) = self.changes.get_mut(&change) {
                    if patchset != c.patchset {
                        return fail(format!("#{}: a verdict on patchset {patchset}, not the newest", change.0));
                    }
                    c.verdict = Some(verdict);
                }
            }
            EventKind::ChangeMerged { change, patchset, basis, .. } => {
                let Some(c) = self.changes.remove(&change) else { return fail(format!("#{} merged without being open", change.0)) };
                if patchset != c.patchset {
                    return fail(format!("#{} merged patchset {patchset}, not its newest", change.0));
                }
                if let Some(b) = c.below
                    && !self.merged.contains(&b)
                {
                    return fail(format!("#{} merged before #{} below it", change.0, b.0));
                }
                let policy = self.repo(c.repo).policy.clone();
                match basis {
                    Basis::Green if c.verdict != Some(Verdict::Green) => {
                        return fail(format!("#{} merged without a green verdict", change.0));
                    }
                    Basis::Policy(_) if !(c.docs_only && policy.allow_red_docs) => {
                        return fail(format!("#{} merged red with no rule that allows it", change.0));
                    }
                    _ => {}
                }
                let covered = c.approvals.iter().fold(0, |acc, (_, m)| acc | m);
                if covered != c.all {
                    return fail(format!("#{} merged with hunks no approval covers", change.0));
                }
                if c.policy_mask != 0 {
                    let people: BTreeSet<Actor> =
                        c.approvals.iter().filter(|(a, m)| a.is_person() && m & c.policy_mask == c.policy_mask).map(|(a, _)| *a).collect();
                    if people.len() < policy.required_approvers as usize {
                        return fail(format!(
                            "#{} merged with {} of the {} people its rule asks for",
                            change.0,
                            people.len(),
                            policy.required_approvers
                        ));
                    }
                }
                if !c.blocking.is_empty() {
                    return fail(format!("#{} merged with a blocking finding open", change.0));
                }
                self.merged.insert(change);
            }
            EventKind::ChangeClosed { change, .. } => {
                self.changes.remove(&change);
            }
            EventKind::RunStarted { run, fork, .. } => {
                self.runs.insert(run, fork);
            }
            EventKind::RunFinished { run, .. } => {
                self.runs.remove(&run);
            }
            EventKind::JobStarted { repo, run, job, grant, reserve_millicents, .. } => {
                if self.runs.get(&run).copied().unwrap_or(true) {
                    return fail(format!("job {} of a fork's run, or of no run, got a machine", job.0));
                }
                let mut scopes = vec![Scope::Tenant, Scope::Repo(repo)];
                scopes.extend(grant.map(Scope::Grant));
                for scope in &scopes {
                    let s = self.spend(t, *scope);
                    if let Some(limit) = s.limit {
                        if s.spent + s.reserved + reserve_millicents > limit {
                            return fail(format!("job {} started past the {scope:?} limit", job.0));
                        }
                        s.reserved += reserve_millicents;
                    }
                }
                let concurrency = self.tenant(t).plan.concurrency;
                let running = self.running.entry(t).or_default();
                *running += 1;
                if *running > concurrency {
                    return fail(format!("{running} jobs at once on a plan of {concurrency}"));
                }
                self.jobs.insert(job, Job { tenant: t, scopes, reserve: reserve_millicents });
            }
            EventKind::UsageMetered { job, millicents, .. } => {
                let Some(j) = self.jobs.get(&job) else { return fail(format!("usage of job {} that never started", job.0)) };
                if millicents > j.reserve {
                    return fail(format!("job {} billed {millicents}, past its reserve of {}", job.0, j.reserve));
                }
                let (tenant, scopes) = (j.tenant, j.scopes.clone());
                for scope in scopes {
                    let s = self.spend(tenant, scope);
                    if let Some(limit) = s.limit {
                        s.spent += millicents;
                        if s.spent > limit {
                            return fail(format!("billed {} past the {scope:?} limit of {limit}", s.spent));
                        }
                    }
                }
            }
            EventKind::JobFinished { job, .. } => {
                if let Some(j) = self.jobs.remove(&job) {
                    for scope in j.scopes {
                        let s = self.spend(j.tenant, scope);
                        if s.limit.is_some() {
                            s.reserved = s.reserved.saturating_sub(j.reserve);
                        }
                    }
                    if let Some(r) = self.running.get_mut(&j.tenant) {
                        *r -= 1;
                    }
                }
            }
            EventKind::LimitRaised { scope, by, limit_millicents } => {
                if !role_with(self.u.seed(), by).may_raise_limits() {
                    return fail(format!("{by:?} raised a limit without the billing role"));
                }
                self.spend(t, scope).limit = Some(limit_millicents);
            }
            EventKind::MonthReset => {
                for ((tenant, _), s) in &mut self.spends {
                    if *tenant == t {
                        s.spent = 0;
                    }
                }
            }
            EventKind::IssueOpened { issue, .. } => {
                self.issues.insert(issue);
            }
            EventKind::IssueClaimed { issue, agent, lease_until_ms } => {
                if !self.issues.contains(&issue) {
                    return fail(format!("issue {} claimed without being open", issue.0));
                }
                if self.claims.contains_key(&issue) {
                    return fail(format!("issue {} claimed twice", issue.0));
                }
                if lease_until_ms <= e.at_ms {
                    return fail(format!("issue {}'s lease ends before it starts", issue.0));
                }
                self.claims.insert(issue, (agent, lease_until_ms));
                self.expiries.insert((lease_until_ms, issue));
            }
            EventKind::ClaimRenewed { issue, agent, lease_until_ms } => {
                match self.claims.get(&issue) {
                    Some(&(holder, until)) if holder == agent && e.at_ms < until => {}
                    _ => return fail(format!("issue {}'s claim renewed by someone not holding it, or after it lapsed", issue.0)),
                }
                self.claims.insert(issue, (agent, lease_until_ms));
                self.expiries.insert((lease_until_ms, issue));
            }
            EventKind::ClaimExpired { issue, agent } => match self.claims.remove(&issue) {
                Some((holder, until)) if holder == agent && until == e.at_ms => {}
                other => return fail(format!("issue {}'s claim lapsed at {}ms, but it was {other:?}", issue.0, e.at_ms)),
            },
            EventKind::IssueClosed { issue, .. } => {
                self.issues.remove(&issue);
                self.claims.remove(&issue);
            }
            EventKind::SecurityAlert { kind, interrupts, alert, .. } => {
                if interrupts != kind.interrupts() {
                    return fail(format!("alert {} interrupts={interrupts}, against the rule", alert.0));
                }
            }
            EventKind::InboxItem { person, kind, notify, .. } => {
                let decision = match kind {
                    InboxKind::NeedsYou(d) => Some(d),
                    _ => None,
                };
                if notify != decision.is_some_and(crate::event::Decision::interrupts) {
                    return fail(format!("an inbox item {kind:?} with notify={notify}, against the rule"));
                }
                if decision.is_some() != e.truth.needed.is_some() || e.truth.person != Some(person) {
                    return fail("an inbox item whose ground truth disagrees with it".to_owned());
                }
            }
            EventKind::MainRed { repo, .. } => {
                if !self.red.insert(repo) {
                    return fail(format!("main of {repo:?} went red twice"));
                }
            }
            EventKind::MainGreen { repo, .. } if !self.red.remove(&repo) => {
                return fail(format!("main of {repo:?} went green without being red"));
            }
            _ => {}
        }
        Ok(())
    }
}

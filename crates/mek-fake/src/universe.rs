//! The world as it stands when the simulation starts: tenants, people, agents, repositories and
//! their history. Nothing is stored: every answer is derived from the seed and the coordinates
//! asked for, so a universe of millions of repositories costs what one does.

use crate::config::{Config, Error, Plan, Profile};
use crate::hash::{h, index, pick, range, splitmix, tag, unit};
use crate::names;
use serde::Serialize;

/// A tenant: an organization, or one developer's account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct TenantId(pub u32);

/// A member of a tenant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct PersonId {
    pub tenant: u32,
    pub n: u32,
}

/// An agent working under a grant from one of a tenant's people.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct AgentId {
    pub tenant: u32,
    pub n: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct RepoId {
    pub tenant: u32,
    pub n: u32,
}

/// Someone outside a tenant: a contributor from a fork, or a stranger with a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct OutsiderId {
    pub tenant: u32,
    pub n: u32,
}

/// Who acted, as mek records the credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum Actor {
    Person(PersonId),
    Agent(AgentId),
    Outsider(OutsiderId),
    /// A review service (`CodeRabbit`, Copilot's review).
    Service(&'static str),
    Mek,
}

impl Actor {
    pub fn is_person(self) -> bool {
        matches!(self, Actor::Person(_))
    }
}

/// Fixed roles for people.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum Role {
    Read,
    Write,
    Maintain,
    Admin,
    Billing,
}

impl Role {
    pub fn may_raise_limits(self) -> bool {
        matches!(self, Role::Admin | Role::Billing)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Tenant {
    pub id: TenantId,
    pub profile: Profile,
    pub name: String,
    pub people: u32,
    pub agents: u32,
    pub repos: u32,
    pub teams: u32,
    pub outsiders: u32,
    pub monorepos: u32,
    pub plan: Plan,
    pub public: bool,
    /// The ecosystem it belongs to: the index of its entry in the configuration.
    pub ecosystem: Option<u32>,
    /// The share of work its agents start.
    pub agent_share: f64,
    pub policy_share: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Person {
    pub id: PersonId,
    pub name: String,
    pub handle: String,
    pub role: Role,
    pub team: u32,
    /// Hours from UTC.
    pub utc_offset: i8,
}

/// What an agent may do, for whom, and how much it may spend.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Grant {
    pub agent: AgentId,
    pub on_behalf_of: PersonId,
    pub actions: &'static [&'static str],
    /// The month's limit, in thousandths of a cent, if the grant has its own.
    pub limit_millicents: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Agent {
    pub id: AgentId,
    pub name: String,
    /// waaagh, hive or github: where the agent runs. mek runs none.
    pub kind: &'static str,
    pub operator: PersonId,
    pub grant: Grant,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Outsider {
    pub id: OutsiderId,
    pub handle: String,
}

/// What a repository's rules say.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Policy {
    /// People a high-risk rule asks for: never more than can approve.
    pub required_approvers: u32,
    /// A change that touches only docs may merge red.
    pub allow_red_docs: bool,
    /// Issues that name checks close when they pass on main; otherwise on landing.
    pub close_on_checks: bool,
    /// Days without activity before a change shows as stale.
    pub stale_days: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Repository {
    pub id: RepoId,
    pub name: String,
    /// `tenant/name`.
    pub full_name: String,
    pub public: bool,
    pub monorepo: bool,
    pub crates: u32,
    /// The pipeline's jobs.
    pub jobs: Vec<&'static str>,
    pub policy: Policy,
    pub limit_millicents: Option<u64>,
    /// Repositories this one depends on.
    pub deps: Vec<RepoId>,
    /// Who works here: its owner first.
    pub people: Vec<PersonId>,
    pub agents: Vec<AgentId>,
    /// Tests known to pass and fail on the same inputs.
    pub flaky_tests: Vec<String>,
    /// Commits of history on main before the simulation starts.
    pub history: u64,
    /// Milliseconds between commits on main, on average.
    pub commit_gap_ms: u64,
}

impl Repository {
    pub fn owner(&self) -> PersonId {
        self.people[0]
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Commit {
    pub repo: RepoId,
    /// Its place on main: 0 is the first commit.
    pub n: u64,
    pub sha: String,
    pub parent: Option<String>,
    pub author: Actor,
    pub message: String,
    pub change_id: String,
    pub at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Branch {
    pub name: String,
    pub head: u64,
}

/// How main's pipeline went on a commit of history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HistoricRun {
    pub commit: u64,
    pub passed: bool,
    pub failure: Option<&'static str>,
    pub seconds: u32,
}

#[derive(Clone, Debug)]
struct Entry {
    profile: Profile,
    first: u32,
    count: u32,
}

/// The seeded world.
#[derive(Clone, Debug)]
pub struct Universe {
    config: Config,
    entries: Vec<Entry>,
    tenants: u32,
}

impl Universe {
    pub fn new(config: Config) -> Result<Universe, Error> {
        config.validate()?;
        let mut entries = Vec::new();
        let mut first = 0u32;
        for (mix, count) in config.tenants.iter().zip(config.tenants_per_entry()) {
            entries.push(Entry { profile: mix.profile, first, count });
            first = first.checked_add(count).ok_or(Error::TooLarge("count"))?;
        }
        Ok(Universe { config, entries, tenants: first })
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn seed(&self) -> u64 {
        self.config.seed
    }

    pub fn tenant_count(&self) -> u32 {
        self.tenants
    }

    pub fn tenants(&self) -> impl Iterator<Item = Tenant> + '_ {
        (0..self.tenants).filter_map(|t| self.tenant(TenantId(t)))
    }

    fn entry(&self, tenant: u32) -> Option<(usize, &Entry)> {
        let i = self.entries.partition_point(|e| e.first <= tenant).checked_sub(1)?;
        let e = &self.entries[i];
        (tenant - e.first < e.count).then_some((i, e))
    }

    pub fn tenant(&self, id: TenantId) -> Option<Tenant> {
        let (entry, e) = self.entry(id.0)?;
        let p = e.profile.preset();
        let s = self.config.volume.scale;
        let x = |k: u64| h(self.seed(), &[tag::TENANT, u64::from(id.0), k]);
        let scaled = |k: u64, (lo, hi): (u32, u32)| range(x(k), lo, hi).saturating_mul(s);
        let repos = scaled(3, p.repos).max(1);
        Some(Tenant {
            id,
            profile: e.profile,
            name: format!("{}-{}", pick(x(0), names::ORG), id.0),
            people: scaled(1, p.people).max(1),
            agents: scaled(2, p.agents),
            repos,
            teams: scaled(4, p.teams).max(1),
            outsiders: scaled(5, p.outsiders),
            monorepos: range(x(6), p.monorepos.0, p.monorepos.1).min(repos),
            plan: Plan {
                concurrency: p.plan.concurrency.saturating_mul(s),
                limit_millicents: p.plan.limit_millicents.map(|l| l.saturating_mul(u64::from(self.config.limit_percent)) / 100),
                ..p.plan
            },
            public: p.public,
            ecosystem: (e.profile == Profile::OssEcosystem).then(|| u32::try_from(entry).unwrap_or(u32::MAX)),
            agent_share: p.agent_share,
            policy_share: p.policy_share,
        })
    }

    pub fn person(&self, id: PersonId) -> Option<Person> {
        let t = self.tenant(TenantId(id.tenant))?;
        if id.n >= t.people {
            return None;
        }
        let x = |k: u64| h(self.seed(), &[tag::PERSON, u64::from(id.tenant), u64::from(id.n), k]);
        let first = pick(x(0), names::FIRST);
        let role = role_with(self.seed(), id);
        Some(Person {
            id,
            name: format!("{first} {}", pick(x(1), names::LAST)),
            handle: format!("{}{}", first.to_ascii_lowercase(), id.n),
            role,
            team: id.n % t.teams,
            utc_offset: utc_offset_with(self.seed(), t.profile, id),
        })
    }

    pub fn agent(&self, id: AgentId) -> Option<Agent> {
        let t = self.tenant(TenantId(id.tenant))?;
        if id.n >= t.agents {
            return None;
        }
        let x = |k: u64| h(self.seed(), &[tag::AGENT, u64::from(id.tenant), u64::from(id.n), k]);
        let operator = operator_with(self.seed(), t.people, id);
        let kind = pick(x(0), names::AGENT_KIND);
        let limit = grant_limit_with(self.seed(), &t, id);
        Some(Agent {
            id,
            name: format!("{kind}-{}", id.n),
            kind,
            operator,
            grant: Grant {
                agent: id,
                on_behalf_of: operator,
                actions: &["change.open", "change.push", "issue.claim", "review.find", "billing.request_raise"],
                limit_millicents: limit,
            },
        })
    }

    pub fn outsider(&self, id: OutsiderId) -> Option<Outsider> {
        let t = self.tenant(TenantId(id.tenant))?;
        if id.n >= t.outsiders {
            return None;
        }
        let x = h(self.seed(), &[tag::OUTSIDER, u64::from(id.tenant), u64::from(id.n)]);
        Some(Outsider { id, handle: format!("{}-{}", pick(x, names::FIRST).to_ascii_lowercase(), x % 10_000) })
    }

    /// How an actor is named on screen.
    pub fn actor_name(&self, actor: Actor) -> String {
        match actor {
            Actor::Person(p) => self.person(p).map_or_else(|| "someone".to_owned(), |p| p.handle),
            Actor::Agent(a) => self.agent(a).map_or_else(|| "an agent".to_owned(), |a| a.name),
            Actor::Outsider(o) => self.outsider(o).map_or_else(|| "a stranger".to_owned(), |o| o.handle),
            Actor::Service(s) => s.to_owned(),
            Actor::Mek => "mek".to_owned(),
        }
    }

    pub fn repositories(&self, tenant: TenantId) -> impl Iterator<Item = Repository> + '_ {
        let n = self.tenant(tenant).map_or(0, |t| t.repos);
        (0..n).filter_map(move |n| self.repository(RepoId { tenant: tenant.0, n }))
    }

    pub fn repository(&self, id: RepoId) -> Option<Repository> {
        let t = self.tenant(TenantId(id.tenant))?;
        if id.n >= t.repos {
            return None;
        }
        let seed = self.seed();
        let x = |k: u64| h(seed, &[tag::REPO, u64::from(id.tenant), u64::from(id.n), k]);
        let preset = t.profile.preset();
        let len = names::REPO.len() as u64;
        let word = names::REPO[index(u64::from(id.n) + x(0) % len, names::REPO.len())];
        let name = if u64::from(id.n) < len { word.to_owned() } else { format!("{word}-{}", id.n) };
        let monorepo = id.n < t.monorepos;
        let crates = if monorepo { range(x(1), 40, 200) } else { range(x(1), 1, 8) };
        let mut jobs: Vec<&'static str> = names::JOB.to_vec();
        let keep = if monorepo { jobs.len() } else { index(x(2), jobs.len() - 3) + 4 };
        jobs.truncate(keep);
        let people = self.crew_people(&t, id, x(3));
        let agents = (0..range(x(4), 1, 4).min(t.agents))
            .map(|k| AgentId { tenant: id.tenant, n: range(h(seed, &[tag::CREW, x(4), u64::from(k)]), 0, t.agents - 1) })
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let approvers = u32::try_from(people.len()).unwrap_or(u32::MAX);
        let flaky_tests = (0..range(x(5), 0, 4))
            .map(|k| {
                let y = h(seed, &[x(5), u64::from(k)]);
                format!("{}_{}s_{}", pick(y, names::NOUN), pick(splitmix(y), names::VERB), k)
            })
            .collect();
        let per_day: u64 = if monorepo {
            200
        } else if t.profile == Profile::Enterprise {
            30
        } else {
            u64::from(range(x(6), 2, 12))
        };
        Some(Repository {
            id,
            full_name: format!("{}/{}", t.name, name),
            name,
            public: t.public,
            monorepo,
            crates,
            jobs,
            policy: Policy {
                required_approvers: preset.required_approvers.min(approvers).max(1),
                allow_red_docs: unit(x(7)) < 0.3,
                close_on_checks: unit(x(8)) < 0.5,
                stale_days: pick(x(9), &[3, 7, 14]),
            },
            limit_millicents: (unit(x(10)) < preset.repo_limit_share).then_some(t.plan.limit_millicents).flatten().map(|l| l / 10),
            deps: self.deps(&t, id, x(11)),
            people,
            agents,
            flaky_tests,
            history: u64::from(self.config.volume.history_commits),
            commit_gap_ms: 86_400_000 / per_day,
        })
    }

    /// Up to 8 of the tenant's people, from the repository's team; the owner first.
    fn crew_people(&self, t: &Tenant, id: RepoId, x: u64) -> Vec<PersonId> {
        let team = id.n % t.teams;
        let in_team = (t.people - team).div_ceil(t.teams).max(1);
        let mut crew: Vec<PersonId> = Vec::new();
        for k in 0..range(x, 1, 8) {
            let member = range(h(self.seed(), &[tag::CREW, x, u64::from(k)]), 0, in_team - 1);
            let n = (team + member * t.teams).min(t.people - 1);
            let p = PersonId { tenant: id.tenant, n };
            if !crew.contains(&p) {
                crew.push(p);
            }
        }
        if t.people <= 10 && !crew.contains(&PersonId { tenant: id.tenant, n: 0 }) {
            crew.insert(0, PersonId { tenant: id.tenant, n: 0 });
        }
        crew
    }

    /// Earlier repositories, so the graph has no cycle: across an ecosystem's organizations, or
    /// within the tenant.
    fn deps(&self, t: &Tenant, id: RepoId, x: u64) -> Vec<RepoId> {
        let first = match t.ecosystem.and_then(|e| self.entries.get(e as usize)) {
            Some(e) => e.first,
            None => id.tenant,
        };
        let mut deps = Vec::new();
        for k in 0..range(x, 0, 5) {
            let y = h(self.seed(), &[tag::DEPS, x, u64::from(k)]);
            let tenant = first + range(y, 0, id.tenant - first);
            let repo = if tenant == id.tenant {
                if id.n == 0 {
                    continue;
                }
                range(splitmix(y), 0, id.n - 1)
            } else {
                let Some(other) = self.tenant(TenantId(tenant)) else { continue };
                range(splitmix(y), 0, other.repos - 1)
            };
            let dep = RepoId { tenant, n: repo };
            if !deps.contains(&dep) {
                deps.push(dep);
            }
        }
        deps
    }

    /// A commit on main. Numbers past the history are the ones the simulation merges.
    pub fn commit(&self, repo: RepoId, n: u64) -> Option<Commit> {
        let r = self.repository(repo)?;
        Some(self.commit_of(&r, n))
    }

    pub(crate) fn commit_of(&self, r: &Repository, n: u64) -> Commit {
        let x = |k: u64| h(self.seed(), &[tag::COMMIT, u64::from(r.id.tenant), u64::from(r.id.n), n, k]);
        let start_ms = self.config.start_unix.saturating_mul(1000);
        let jitter = x(3) % (r.commit_gap_ms / 2).max(1);
        let at_ms = if n < r.history {
            start_ms.saturating_sub((r.history - n).saturating_mul(r.commit_gap_ms)).saturating_add(jitter)
        } else {
            start_ms.saturating_add((n - r.history).saturating_mul(r.commit_gap_ms)).saturating_add(jitter)
        };
        let author = if !r.agents.is_empty() && unit(x(1)) < 0.6 {
            Actor::Agent(r.agents[index(x(2), r.agents.len())])
        } else {
            Actor::Person(r.people[index(x(2), r.people.len())])
        };
        Commit {
            repo: r.id,
            n,
            sha: self.sha(r.id, n),
            parent: n.checked_sub(1).map(|p| self.sha(r.id, p)),
            author,
            message: format!("{} the {} in {}", names::capitalized(pick(x(4), names::VERB)), pick(x(5), names::NOUN), r.name),
            change_id: format!("I{:016x}{:08x}", x(6), x(7) >> 32),
            at_ms,
        }
    }

    /// A commit's id: 40 hex digits.
    pub fn sha(&self, repo: RepoId, n: u64) -> String {
        let x = |k: u64| h(self.seed(), &[tag::COMMIT, u64::from(repo.tenant), u64::from(repo.n), n, 100 + k]);
        format!("{:016x}{:016x}{:08x}", x(0), x(1), x(2) >> 32)
    }

    /// Main's history, newest first, generated as it is read.
    pub fn history(&self, repo: RepoId) -> impl Iterator<Item = Commit> + '_ {
        let r = self.repository(repo);
        let n = r.as_ref().map_or(0, |r| r.history);
        (0..n).rev().filter_map(move |k| r.as_ref().map(|r| self.commit_of(r, k)))
    }

    pub fn branches(&self, repo: RepoId) -> Vec<Branch> {
        let Some(r) = self.repository(repo) else { return Vec::new() };
        let head = r.history.saturating_sub(1);
        let x = |k: u64| h(self.seed(), &[tag::REPO, u64::from(repo.tenant), u64::from(repo.n), 50 + k]);
        let mut branches = vec![Branch { name: "main".to_owned(), head }];
        for k in 0..range(x(0), 0, 3) {
            let back = x(10 + u64::from(k)) % r.history.max(1);
            branches.push(Branch { name: format!("release/1.{k}"), head: head.saturating_sub(back) });
        }
        for (k, agent) in r.agents.iter().enumerate() {
            let name = self.agent(*agent).map_or_else(String::new, |a| a.name);
            branches.push(Branch { name: format!("agent/{name}/{}", pick(x(20 + k as u64), names::NOUN)), head });
        }
        branches
    }

    /// The crates of a repository.
    fn crate_names(r: &Repository) -> Vec<String> {
        (0..r.crates)
            .map(|i| if i == 0 { r.name.clone() } else { format!("{}-{}{i}", r.name, names::NOUN[i as usize % names::NOUN.len()]) })
            .collect()
    }

    /// The paths in a repository.
    pub fn tree(&self, repo: RepoId, _commit: u64) -> Vec<String> {
        let Some(r) = self.repository(repo) else { return Vec::new() };
        let mut paths: Vec<String> = names::LANGUAGE_FILES.iter().map(|s| (*s).to_owned()).collect();
        if r.public {
            paths.push("SECURITY.md".to_owned());
        }
        for (i, c) in Self::crate_names(&r).iter().enumerate() {
            paths.push(format!("crates/{c}/Cargo.toml"));
            paths.push(format!("crates/{c}/src/lib.rs"));
            let x = h(self.seed(), &[tag::FILE, u64::from(repo.tenant), u64::from(repo.n), i as u64]);
            for m in 0..range(x, 1, 5) {
                paths.push(format!("crates/{c}/src/{}.rs", names::NOUN[index(x.wrapping_add(u64::from(m)), names::NOUN.len())]));
            }
        }
        paths.sort();
        paths.dedup();
        paths
    }

    fn path_hash(&self, repo: RepoId, path: &str) -> u64 {
        path.bytes().fold(h(self.seed(), &[tag::FILE, u64::from(repo.tenant), u64::from(repo.n)]), |acc, b| splitmix(acc ^ u64::from(b)))
    }

    /// How many commits apart a file changes.
    fn period(&self, repo: RepoId, path: &str) -> u64 {
        1 + self.path_hash(repo, path) % 60
    }

    /// The paths a commit changed.
    pub fn changed_paths(&self, repo: RepoId, commit: u64) -> Vec<String> {
        self.tree(repo, commit).into_iter().filter(|p| commit.is_multiple_of(self.period(repo, p))).collect()
    }

    /// A file's text at a commit.
    pub fn file(&self, repo: RepoId, commit: u64, path: &str) -> Option<String> {
        let r = self.repository(repo)?;
        if !self.tree(repo, commit).iter().any(|p| p == path) {
            return None;
        }
        let version = commit / self.period(repo, path);
        let x = |k: u64| h(self.path_hash(repo, path), &[version, k]);
        let text = if is_rust(path) {
            rust_module(&r, x(0), version)
        } else if path.ends_with("Cargo.toml") {
            format!(
                "[package]\nname = \"{}\"\nversion = \"0.{}.{}\"\nedition = \"2024\"\n",
                path.split('/').nth(1).unwrap_or(&r.name),
                version / 10,
                version % 10
            )
        } else if path == "Cargo.lock" {
            let mut lock = String::from("version = 4\n");
            for d in &r.deps {
                if let Some(dep) = self.repository(*d) {
                    lock.push_str(&format!("\n[[package]]\nname = \"{}\"\nversion = \"1.{}.0\"\n", dep.name, x(1) % 20));
                }
            }
            lock
        } else if path == "mek/pull-request.js" {
            let mut js = String::from("export default function pipeline(pr) {\n");
            for j in &r.jobs {
                js.push_str(&format!("  pr.job(\"{j}\");\n"));
            }
            js.push_str("}\n");
            js
        } else if path == "SECURITY.md" {
            "# Security\n\nReport a vulnerability with mek's private report form. Don't open an issue.\n".to_owned()
        } else {
            format!("# {}\n\n{} {} for {}.\n", r.name, names::capitalized(pick(x(2), names::VERB)), pick(x(3), names::NOUN), r.full_name)
        };
        Some(text)
    }

    /// How main's pipeline went on a commit of history.
    pub fn main_run(&self, repo: RepoId, commit: u64) -> Option<HistoricRun> {
        let r = self.repository(repo)?;
        let x = |k: u64| h(self.seed(), &[tag::COMMIT, u64::from(repo.tenant), u64::from(repo.n), commit, 200 + k]);
        let passed = unit(x(0)) >= 0.03;
        Some(HistoricRun {
            commit,
            passed,
            failure: (!passed).then(|| pick(x(1), names::FAILURE).0),
            seconds: range(x(2), 60, if r.monorepo { 1_800 } else { 600 }),
        })
    }
}

/// A person's role, without deriving the rest of them.
pub(crate) fn role_with(seed: u64, id: PersonId) -> Role {
    match id.n {
        0 => Role::Admin,
        1 => Role::Billing,
        _ => match unit(h(seed, &[tag::PERSON, u64::from(id.tenant), u64::from(id.n), 2])) {
            u if u < 0.15 => Role::Maintain,
            u if u < 0.85 => Role::Write,
            _ => Role::Read,
        },
    }
}

/// Where a person lives, without deriving the rest of them.
pub(crate) fn utc_offset_with(seed: u64, profile: Profile, id: PersonId) -> i8 {
    pick(h(seed, &[tag::PERSON, u64::from(id.tenant), u64::from(id.n), 3]), profile.preset().time_zones)
}

/// Whose agent it is, without deriving the rest of it: one of the first twentieth of the people.
pub(crate) fn operator_with(seed: u64, people: u32, id: AgentId) -> PersonId {
    let operators = (people / 20).max(1);
    PersonId { tenant: id.tenant, n: range(h(seed, &[tag::AGENT, u64::from(id.tenant), u64::from(id.n), 1]), 0, operators - 1) }
}

/// Whether an agent's grant has a limit of its own, without deriving the rest of it.
pub(crate) fn grant_limit_with(seed: u64, t: &Tenant, id: AgentId) -> Option<u64> {
    (unit(h(seed, &[tag::AGENT, u64::from(id.tenant), u64::from(id.n), 2])) < t.profile.preset().grant_limit_share)
        .then_some(t.plan.limit_millicents)
        .flatten()
        .map(|l| l / 20)
}

fn is_rust(path: &str) -> bool {
    std::path::Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("rs"))
}

/// A Rust module: functions, and tests that call them.
fn rust_module(r: &Repository, x: u64, version: u64) -> String {
    let mut out = format!("//! The {} of {}, version {version}.\n\n", pick(x, names::NOUN), r.name);
    let fns = range(x, 2, 6);
    let mut names_used = Vec::new();
    for k in 0..fns {
        let y = splitmix(x ^ u64::from(k));
        let name = format!("{}_{}", pick(y, names::VERB), pick(splitmix(y), names::NOUN));
        out.push_str(&format!(
            "pub fn {name}(input: &[u8]) -> Option<usize> {{\n    let n = input.len().checked_mul({})?;\n    Some(n % {})\n}}\n\n",
            1 + y % 7,
            2 + y % 97
        ));
        names_used.push(name);
    }
    out.push_str("#[cfg(test)]\nmod tests {\n    use super::*;\n");
    for name in &names_used {
        out.push_str(&format!("\n    #[test]\n    fn {name}_handles_empty() {{\n        assert_eq!({name}(&[]), Some(0));\n    }}\n"));
    }
    for t in &r.flaky_tests {
        out.push_str(&format!("\n    #[test]\n    fn {t}() {{\n        // Depends on timing.\n    }}\n"));
    }
    out.push_str("}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_profile_derives_a_tenant_people_agents_and_repositories() {
        let u = Universe::new(Config::mix(&[
            (Profile::Solo, 2),
            (Profile::SmallTeam, 1),
            (Profile::OssOrg, 1),
            (Profile::OssEcosystem, 1),
            (Profile::Enterprise, 1),
        ]))
        .expect("valid");
        assert_eq!(u.tenant_count(), 2 + 1 + 1 + 40 + 1);
        assert!(u.tenant(TenantId(u.tenant_count())).is_none());
        for t in u.tenants() {
            let owner = u.person(PersonId { tenant: t.id.0, n: 0 }).expect("an owner");
            assert_eq!(owner.role, Role::Admin);
            assert!(u.person(PersonId { tenant: t.id.0, n: t.people }).is_none());
            let r = u.repository(RepoId { tenant: t.id.0, n: t.repos - 1 }).expect("a repository");
            assert_ne!(r.people.len(), 0);
            assert!(r.policy.required_approvers as usize <= r.people.len());
            for d in &r.deps {
                assert!((d.tenant, d.n) < (r.id.tenant, r.id.n), "deps point back: {d:?} from {:?}", r.id);
                assert!(u.repository(*d).is_some());
            }
            if t.agents > 0 {
                let a = u.agent(AgentId { tenant: t.id.0, n: t.agents - 1 }).expect("an agent");
                assert!(a.operator.n < t.people);
            }
        }
        let e = u.tenants().find(|t| t.profile == Profile::Enterprise).expect("enterprise");
        assert!(e.people >= 2_000 && e.monorepos >= 1);
        assert!(u.repository(RepoId { tenant: e.id.0, n: 0 }).expect("a monorepo").monorepo);
    }

    #[test]
    fn history_is_lazy_ordered_and_files_change_with_their_commits() {
        let u = Universe::new(Config::profile(Profile::SmallTeam).seed(3)).expect("valid");
        let repo = RepoId { tenant: 0, n: 0 };
        let mut it = u.history(repo);
        let head = it.next().expect("a head");
        let prev = it.next().expect("a parent");
        assert_eq!(head.parent.as_deref(), Some(prev.sha.as_str()));
        assert!(head.at_ms > prev.at_ms);
        assert_eq!(head.sha.len(), 40);
        assert_eq!(u.history(repo).count() as u64, u.repository(repo).expect("repo").history);
        let tree = u.tree(repo, head.n);
        assert!(tree.iter().any(|p| p == "mek/pull-request.js"));
        let changed = u.changed_paths(repo, head.n);
        for p in tree.iter().filter(|p| is_rust(p)) {
            let before = u.file(repo, head.n - 1, p).expect("in the tree");
            let after = u.file(repo, head.n, p).expect("in the tree");
            assert_eq!(before != after, changed.contains(p), "{p}");
        }
        assert!(u.file(repo, head.n, "nope.rs").is_none());
        assert!(u.branches(repo).iter().any(|b| b.name == "main"));
        assert!(u.main_run(repo, head.n).is_some());
    }

    #[test]
    fn the_same_seed_derives_the_same_world() {
        let a = Universe::new(Config::profile(Profile::Enterprise).seed(9)).expect("valid");
        let b = Universe::new(Config::profile(Profile::Enterprise).seed(9)).expect("valid");
        let c = Universe::new(Config::profile(Profile::Enterprise).seed(10)).expect("valid");
        let repo = RepoId { tenant: 0, n: 17 };
        assert_eq!(a.repository(repo), b.repository(repo));
        assert_eq!(a.commit(repo, 5), b.commit(repo, 5));
        assert_ne!(a.commit(repo, 5), c.commit(repo, 5));
    }
}

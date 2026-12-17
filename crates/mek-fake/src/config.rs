//! What to simulate: which kinds of organization, how many of everything, and how often things
//! happen. Typed, with serde; [`Config::from_toml`] reads it from a file. Counts come from outside,
//! so every product of them is checked here, once, and the rest of the crate works from the
//! validated numbers.
#![deny(clippy::arithmetic_side_effects)]

use serde::{Deserialize, Serialize};

/// A kind of organization, each a preset of sizes and habits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Profile {
    /// One developer and their agents, on the free tier.
    Solo,
    /// 3 to 10 people on a team plan.
    SmallTeam,
    /// An open source organization: maintainers, outside contributors from forks, strangers' requests.
    OssOrg,
    /// Many open source organizations whose repositories depend on each other.
    OssEcosystem,
    /// Thousands of people in many teams, monorepos, policies and agent fleets.
    Enterprise,
}

impl Profile {
    pub const ALL: &[Profile] = &[Profile::Solo, Profile::SmallTeam, Profile::OssOrg, Profile::OssEcosystem, Profile::Enterprise];

    pub fn as_str(self) -> &'static str {
        match self {
            Profile::Solo => "solo",
            Profile::SmallTeam => "small-team",
            Profile::OssOrg => "oss-org",
            Profile::OssEcosystem => "oss-ecosystem",
            Profile::Enterprise => "enterprise",
        }
    }

    pub fn parse(name: &str) -> Option<Profile> {
        Profile::ALL.iter().copied().find(|p| p.as_str() == name)
    }

    /// The sizes and habits of one tenant of this kind, before [`Volume::scale`].
    pub fn preset(self) -> Preset {
        let base = Preset {
            orgs: 1,
            people: (1, 1),
            agents: (1, 3),
            repos: (2, 6),
            teams: (1, 1),
            outsiders: (0, 0),
            monorepos: (0, 0),
            agent_share: 0.8,
            public: false,
            plan: Plan::FREE,
            time_zones: &[0],
            repo_limit_share: 0.0,
            grant_limit_share: 0.0,
            policy_share: 0.1,
            required_approvers: 1,
        };
        match self {
            Profile::Solo => Preset { public: true, time_zones: &[-8, -5, 0, 1, 9], ..base },
            Profile::SmallTeam => Preset {
                people: (3, 10),
                agents: (3, 12),
                repos: (6, 20),
                plan: Plan::TEAM,
                time_zones: &[-5, 0, 1],
                repo_limit_share: 0.1,
                grant_limit_share: 0.3,
                policy_share: 0.2,
                ..base
            },
            Profile::OssOrg => Preset {
                people: (8, 40),
                agents: (4, 20),
                repos: (10, 60),
                teams: (1, 6),
                outsiders: (200, 2_000),
                agent_share: 0.5,
                public: true,
                plan: Plan::OSS,
                time_zones: &[-8, -5, -3, 0, 1, 2, 3, 5, 8, 9, 10],
                grant_limit_share: 0.2,
                ..base
            },
            Profile::OssEcosystem => Preset {
                orgs: 40,
                people: (2, 12),
                agents: (1, 6),
                repos: (3, 25),
                outsiders: (50, 500),
                agent_share: 0.5,
                public: true,
                plan: Plan::OSS,
                time_zones: &[-8, -6, -5, -3, 0, 1, 2, 3, 5, 8, 9, 10, 12],
                ..base
            },
            Profile::Enterprise => Preset {
                people: (2_000, 5_000),
                agents: (500, 2_000),
                repos: (300, 1_000),
                teams: (50, 200),
                monorepos: (1, 3),
                agent_share: 0.85,
                plan: Plan::ENTERPRISE,
                time_zones: &[-8, -5, 0, 1, 5, 8],
                repo_limit_share: 0.2,
                grant_limit_share: 0.5,
                policy_share: 0.35,
                required_approvers: 2,
                ..base
            },
        }
    }
}

/// A plan: how many jobs at once, and the month's limit in thousandths of a cent (`None`: the free
/// tier, which is never billed).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub name: &'static str,
    pub concurrency: u32,
    pub limit_millicents: Option<u64>,
}

impl Plan {
    pub const FREE: Plan = Plan { name: "free", concurrency: 1, limit_millicents: None };
    pub const OSS: Plan = Plan { name: "oss", concurrency: 2, limit_millicents: Some(2_500_000) };
    pub const TEAM: Plan = Plan { name: "team", concurrency: 6, limit_millicents: Some(20_000_000) };
    pub const ENTERPRISE: Plan = Plan { name: "enterprise", concurrency: 200, limit_millicents: Some(5_000_000_000) };
}

/// One kind of tenant's sizes (inclusive ranges, before scaling) and habits.
#[derive(Clone, Copy, Debug)]
pub struct Preset {
    /// Tenants per counted entry: an ecosystem is many organizations.
    pub orgs: u32,
    pub people: (u32, u32),
    pub agents: (u32, u32),
    pub repos: (u32, u32),
    pub teams: (u32, u32),
    /// People outside the tenant who send changes from forks and requests.
    pub outsiders: (u32, u32),
    pub monorepos: (u32, u32),
    /// The share of work agents start.
    pub agent_share: f64,
    pub public: bool,
    pub plan: Plan,
    /// Hours from UTC where its people live.
    pub time_zones: &'static [i8],
    /// The share of repositories with a limit of their own.
    pub repo_limit_share: f64,
    /// The share of agent grants with a limit of their own.
    pub grant_limit_share: f64,
    /// The share of changes that touch code a high-risk rule matches.
    pub policy_share: f64,
    /// People a high-risk rule asks for.
    pub required_approvers: u32,
}

/// Some tenants of one kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mix {
    pub profile: Profile,
    #[serde(default = "one")]
    pub count: u32,
}

fn one() -> u32 {
    1
}

/// A preset of [`Volume`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Level {
    Medium,
    High,
    Ridiculous,
}

/// How much of everything.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "VolumeSpec", into = "VolumeSpec")]
pub struct Volume {
    /// Multiplies people, agents, repositories and an ecosystem's organizations.
    pub scale: u32,
    /// Things that start on their own, per simulated second, at the busiest hour; each brings the
    /// events that follow from it (runs, jobs, reviews, merges).
    pub events_per_second: f64,
    /// Commits of history behind every repository's main, generated when asked for.
    pub history_commits: u32,
    /// Repositories with live state at once. Activity follows a power law over them; the rest are
    /// history only. This bounds the simulation's memory, whatever the size of the universe.
    pub active_repos: u32,
    /// Open changes a repository holds before its owner closes stale ones.
    pub max_open_changes: u32,
    pub max_open_issues: u32,
    /// Inbox items kept for queries, newest first.
    pub inbox_window: u32,
}

impl Volume {
    pub fn level(level: Level) -> Volume {
        match level {
            Level::Medium => Volume {
                scale: 1,
                events_per_second: 0.05,
                history_commits: 2_000,
                active_repos: 64,
                max_open_changes: 24,
                max_open_issues: 48,
                inbox_window: 4_096,
            },
            Level::High => Volume {
                scale: 10,
                events_per_second: 5.0,
                history_commits: 50_000,
                active_repos: 2_000,
                max_open_changes: 32,
                max_open_issues: 64,
                inbox_window: 16_384,
            },
            Level::Ridiculous => Volume {
                scale: 1_000,
                events_per_second: 500.0,
                history_commits: 10_000_000,
                active_repos: 50_000,
                max_open_changes: 48,
                max_open_issues: 96,
                inbox_window: 65_536,
            },
        }
    }
}

impl Default for Volume {
    fn default() -> Volume {
        Volume::level(Level::Medium)
    }
}

/// [`Volume`] as written: a level, and any field that overrides it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct VolumeSpec {
    level: Option<Level>,
    scale: Option<u32>,
    events_per_second: Option<f64>,
    history_commits: Option<u32>,
    active_repos: Option<u32>,
    max_open_changes: Option<u32>,
    max_open_issues: Option<u32>,
    inbox_window: Option<u32>,
}

impl From<VolumeSpec> for Volume {
    fn from(s: VolumeSpec) -> Volume {
        let base = Volume::level(s.level.unwrap_or(Level::Medium));
        Volume {
            scale: s.scale.unwrap_or(base.scale),
            events_per_second: s.events_per_second.unwrap_or(base.events_per_second),
            history_commits: s.history_commits.unwrap_or(base.history_commits),
            active_repos: s.active_repos.unwrap_or(base.active_repos),
            max_open_changes: s.max_open_changes.unwrap_or(base.max_open_changes),
            max_open_issues: s.max_open_issues.unwrap_or(base.max_open_issues),
            inbox_window: s.inbox_window.unwrap_or(base.inbox_window),
        }
    }
}

impl From<Volume> for VolumeSpec {
    fn from(v: Volume) -> VolumeSpec {
        VolumeSpec {
            level: None,
            scale: Some(v.scale),
            events_per_second: Some(v.events_per_second),
            history_commits: Some(v.history_commits),
            active_repos: Some(v.active_repos),
            max_open_changes: Some(v.max_open_changes),
            max_open_issues: Some(v.max_open_issues),
            inbox_window: Some(v.inbox_window),
        }
    }
}

/// How often things happen. Weights choose what starts on its own; the rest are probabilities.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rates {
    // What starts on its own, by weight.
    pub open_change: f64,
    pub push: f64,
    pub review: f64,
    pub open_issue: f64,
    pub claim_issue: f64,
    pub stranger_request: f64,
    pub settings_change: f64,
    pub security: f64,
    pub private_report: f64,
    pub release_day: f64,
    pub incident: f64,
    pub cve_wave: f64,
    pub flaky_burst: f64,
    pub agent_terminal: f64,
    pub org_churn: f64,
    // What follows, by probability.
    /// A job that ran fails for the change's own fault.
    pub ci_fail: f64,
    /// A test of the repository's flaky list fails on inputs it passed on.
    pub flaky: f64,
    /// An agent pushes a fix after its change went red.
    pub fix_forward: f64,
    /// A merge turns main red.
    pub main_break: f64,
    /// An agent takes on a red main before a person is needed.
    pub main_fix_by_agent: f64,
    pub blocking_finding: f64,
    /// An agent disputes a blocking finding instead of fixing it.
    pub dispute: f64,
    /// A job's inputs match an earlier passed result.
    pub reuse: f64,
    /// A vulnerable function is called.
    pub reachable: f64,
    /// An agent at a limit asks for a raise.
    pub raise_request: f64,
    /// A billing admin grants a raise.
    pub raise_granted: f64,
    /// A merge queue batch fails and is bisected.
    pub batch_fail: f64,
    /// A new change stacks on the author's open one.
    pub stack: f64,
    /// An outside contributor's change, in a public repository.
    pub fork: f64,
    /// An agent works on the issue it claimed; otherwise the claim lapses.
    pub claim_followed: f64,
    /// An operator delegates an alert to their agent.
    pub delegate: f64,
    /// A maintainer accepts a stranger's request as an issue.
    pub accept_request: f64,
    /// A change touches only docs.
    pub docs_only: f64,
    /// An agent terminal stops to ask for permission.
    pub permission_prompt: f64,
}

impl Default for Rates {
    fn default() -> Rates {
        Rates {
            open_change: 10.0,
            push: 3.0,
            review: 5.0,
            open_issue: 1.5,
            claim_issue: 1.5,
            stranger_request: 1.0,
            settings_change: 0.3,
            security: 0.6,
            private_report: 0.05,
            release_day: 0.03,
            incident: 0.02,
            cve_wave: 0.02,
            flaky_burst: 0.05,
            agent_terminal: 4.0,
            org_churn: 0.2,
            ci_fail: 0.12,
            flaky: 0.03,
            fix_forward: 0.8,
            main_break: 0.04,
            main_fix_by_agent: 0.7,
            blocking_finding: 0.15,
            dispute: 0.3,
            reuse: 0.45,
            reachable: 0.3,
            raise_request: 0.6,
            raise_granted: 0.7,
            batch_fail: 0.05,
            stack: 0.25,
            fork: 0.35,
            claim_followed: 0.75,
            delegate: 0.6,
            accept_request: 0.5,
            docs_only: 0.08,
            permission_prompt: 0.15,
        }
    }
}

impl Rates {
    /// The weights of what starts on its own, in the order the simulation reads them.
    pub(crate) fn weights(&self) -> Vec<f64> {
        vec![
            self.open_change,
            self.push,
            self.review,
            self.open_issue,
            self.claim_issue,
            self.stranger_request,
            self.settings_change,
            self.security,
            self.private_report,
            self.release_day,
            self.incident,
            self.cve_wave,
            self.flaky_burst,
            self.agent_terminal,
            self.org_churn,
        ]
    }

    fn probabilities(&self) -> Vec<(&'static str, f64)> {
        vec![
            ("ci_fail", self.ci_fail),
            ("flaky", self.flaky),
            ("fix_forward", self.fix_forward),
            ("main_break", self.main_break),
            ("main_fix_by_agent", self.main_fix_by_agent),
            ("blocking_finding", self.blocking_finding),
            ("dispute", self.dispute),
            ("reuse", self.reuse),
            ("reachable", self.reachable),
            ("raise_request", self.raise_request),
            ("raise_granted", self.raise_granted),
            ("batch_fail", self.batch_fail),
            ("stack", self.stack),
            ("fork", self.fork),
            ("claim_followed", self.claim_followed),
            ("delegate", self.delegate),
            ("accept_request", self.accept_request),
            ("docs_only", self.docs_only),
            ("permission_prompt", self.permission_prompt),
        ]
    }
}

/// The whole configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub seed: u64,
    /// Where simulated time starts, in seconds since the Unix epoch. History lies before it.
    pub start_unix: u64,
    pub tenants: Vec<Mix>,
    pub volume: Volume,
    pub rates: Rates,
    /// Every limit (plans', repositories', grants') in percent of its preset: lower it to see work
    /// wait at limits sooner.
    pub limit_percent: u32,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            seed: 0,
            // 2026-12-14T00:00:00Z, a Monday.
            start_unix: 1_765_670_400,
            tenants: vec![Mix { profile: Profile::SmallTeam, count: 1 }],
            volume: Volume::default(),
            rates: Rates::default(),
            limit_percent: 100,
        }
    }
}

/// Why a configuration can't be simulated.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("the configuration isn't valid TOML for mek-fake: {0}")]
    Toml(String),
    #[error("no tenants: add a [[tenants]] entry with a profile")]
    NoTenants,
    #[error("{0} must be at least 1")]
    Zero(&'static str),
    #[error("{0} is too large: the universe would have more than 2^32 of something")]
    TooLarge(&'static str),
    #[error("{0} must be a number from 0 to 1")]
    Probability(&'static str),
    #[error("the weights must be finite, not negative, and not all 0")]
    Weights,
    #[error("events_per_second must be more than 0 and at most 10^9")]
    Rate,
}

impl Config {
    /// One tenant of a profile, at medium volume.
    pub fn profile(profile: Profile) -> Config {
        Config { tenants: vec![Mix { profile, count: 1 }], ..Config::default() }
    }

    /// Several kinds in one universe.
    pub fn mix(mix: &[(Profile, u32)]) -> Config {
        Config { tenants: mix.iter().map(|&(profile, count)| Mix { profile, count }).collect(), ..Config::default() }
    }

    #[must_use]
    pub fn seed(mut self, seed: u64) -> Config {
        self.seed = seed;
        self
    }

    #[must_use]
    pub fn level(mut self, level: Level) -> Config {
        self.volume = Volume::level(level);
        self
    }

    #[must_use]
    pub fn volume(mut self, volume: Volume) -> Config {
        self.volume = volume;
        self
    }

    #[must_use]
    pub fn rates(mut self, rates: Rates) -> Config {
        self.rates = rates;
        self
    }

    /// Reads a configuration and checks it.
    pub fn from_toml(text: &str) -> Result<Config, Error> {
        let config: Config = toml::from_str(text).map_err(|e| Error::Toml(e.to_string()))?;
        config.validate()?;
        Ok(config)
    }

    /// Checks that every count fits and every rate is one.
    pub fn validate(&self) -> Result<(), Error> {
        let v = &self.volume;
        if self.limit_percent == 0 {
            return Err(Error::Zero("limit_percent"));
        }
        for (name, n) in [
            ("scale", v.scale),
            ("history_commits", v.history_commits),
            ("active_repos", v.active_repos),
            ("max_open_changes", v.max_open_changes),
            ("max_open_issues", v.max_open_issues),
            ("inbox_window", v.inbox_window),
        ] {
            if n == 0 {
                return Err(Error::Zero(name));
            }
        }
        if !(v.events_per_second.is_finite() && v.events_per_second > 0.0 && v.events_per_second <= 1e9) {
            return Err(Error::Rate);
        }
        if self.tenants.is_empty() {
            return Err(Error::NoTenants);
        }
        let mut total: u32 = 0;
        for mix in &self.tenants {
            if mix.count == 0 {
                return Err(Error::Zero("count"));
            }
            let preset = mix.profile.preset();
            let tenants = mix
                .count
                .checked_mul(preset.orgs)
                .and_then(|n| if preset.orgs > 1 { n.checked_mul(v.scale) } else { Some(n) })
                .ok_or(Error::TooLarge("count"))?;
            total = total.checked_add(tenants).ok_or(Error::TooLarge("count"))?;
            for (name, (_, hi)) in [
                ("people", preset.people),
                ("agents", preset.agents),
                ("repos", preset.repos),
                ("teams", preset.teams),
                ("outsiders", preset.outsiders),
            ] {
                hi.checked_mul(v.scale).ok_or(Error::TooLarge(name))?;
            }
        }
        // Commit numbers grow past history as the simulation merges; leave room for that.
        v.history_commits.checked_mul(4).ok_or(Error::TooLarge("history_commits"))?;
        for (name, p) in self.rates.probabilities() {
            if !(0.0..=1.0).contains(&p) {
                return Err(Error::Probability(name));
            }
        }
        let weights = self.rates.weights();
        if weights.iter().any(|w| !w.is_finite() || *w < 0.0) || weights.iter().all(|w| *w == 0.0) {
            return Err(Error::Weights);
        }
        Ok(())
    }

    /// Tenants per entry, in order: validated, so the products fit.
    pub(crate) fn tenants_per_entry(&self) -> Vec<u32> {
        self.tenants
            .iter()
            .map(|mix| {
                let orgs = mix.profile.preset().orgs;
                let n = mix.count.saturating_mul(orgs);
                if orgs > 1 { n.saturating_mul(self.volume.scale) } else { n }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_have_one_spelling() {
        for p in Profile::ALL {
            assert_eq!(Profile::parse(p.as_str()), Some(*p));
        }
        assert_eq!(Profile::parse("Solo"), None);
    }

    #[test]
    fn a_file_reads_with_a_level_and_overrides() {
        let config = Config::from_toml(
            r#"
            seed = 7
            [[tenants]]
            profile = "enterprise"
            [[tenants]]
            profile = "oss-ecosystem"
            count = 2
            [volume]
            level = "high"
            active_repos = 10
            [rates]
            main_break = 0.5
            "#,
        )
        .expect("valid");
        assert_eq!(config.seed, 7);
        assert_eq!(config.tenants.len(), 2);
        assert_eq!(config.tenants[0].count, 1);
        assert_eq!(config.volume.scale, 10);
        assert_eq!(config.volume.active_repos, 10);
        assert!((config.rates.main_break - 0.5).abs() < f64::EPSILON);
        assert!((config.rates.ci_fail - Rates::default().ci_fail).abs() < f64::EPSILON);
    }

    #[test]
    fn what_cant_be_simulated_is_refused() {
        assert!(matches!(Config::from_toml("seed = \"x\""), Err(Error::Toml(_))));
        assert!(matches!(Config::from_toml("colour = 1"), Err(Error::Toml(_))));
        assert_eq!(Config { tenants: vec![], ..Config::default() }.validate(), Err(Error::NoTenants));
        let mut big = Config::profile(Profile::Enterprise);
        big.volume.scale = u32::MAX;
        assert_eq!(big.validate(), Err(Error::TooLarge("people")));
        let mut eco = Config::mix(&[(Profile::OssEcosystem, u32::MAX)]);
        eco.volume.scale = 1;
        assert_eq!(eco.validate(), Err(Error::TooLarge("count")));
        let mut p = Config::default();
        p.rates.flaky = 1.5;
        assert_eq!(p.validate(), Err(Error::Probability("flaky")));
        let mut w = Config::default();
        w.rates.open_change = f64::NAN;
        assert_eq!(w.validate(), Err(Error::Weights));
        let mut r = Config::default();
        r.volume.events_per_second = 0.0;
        assert_eq!(r.validate(), Err(Error::Rate));
        let mut z = Config::default();
        z.volume.active_repos = 0;
        assert_eq!(z.validate(), Err(Error::Zero("active_repos")));
        for level in [Level::Medium, Level::High, Level::Ridiculous] {
            for p in Profile::ALL {
                Config::profile(*p).level(level).validate().expect("presets are valid");
            }
        }
    }
}

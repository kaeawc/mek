//! A digital twin of the forge: a seeded, procedural simulation of everything mek shows, from one
//! developer to an open source ecosystem to an enterprise, at medium to absurd volume.
//!
//! - [`Universe`]: the world as it stands, derived from the seed on demand: tenants, people, agents
//!   and their grants, repositories, their history, files and code. Nothing is stored.
//! - [`Simulation`]: the world in motion, an endless [`Iterator`] of [`Event`]s in simulated time
//!   ([`mek_core::clock::Fake`]), each with its ground truth ([`Truth`]): the cause it folds into,
//!   whose attention it competes for, and whether that person had to decide, by when.
//! - [`status`]: every event as a Program Status Protocol record (OSC 7501, revision 0.4).
//! - [`Monitor`]: mek's rules, checked from the outside against a stream.
//! - [`attention`]: scores a fold of the stream against the ground truth.
//! - [`Forge`] and [`Twin`]: the seam to mek-cli and the app.
//!
//! The same seed and configuration give the same universe and the same stream.

pub mod attention;
pub mod config;
pub mod event;
pub mod forge;
mod hash;
pub mod monitor;
mod names;
pub mod pace;
pub mod sim;
pub mod status;
pub mod universe;

pub use config::{Config, Level, Mix, Profile, Rates, Volume};
pub use event::{Event, EventKind, Truth};
pub use forge::{Forge, Twin};
pub use monitor::{Monitor, Violation};
pub use pace::Paced;
pub use sim::{Footprint, Simulation};
pub use universe::Universe;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attention::{ByCause, RawFeed, score};
    use crate::config::{Level, Profile};
    use crate::event::{CauseKind, Decision, InboxKind, Terminal};
    use crate::status::{BlockKind, Board};
    use std::collections::BTreeMap;
    use tear_pbt::prelude::*;
    use tear_pbt::property;

    fn sim(config: Config) -> Simulation {
        Universe::new(config).expect("a valid configuration").simulate()
    }

    fn counts(events: &[Event]) -> BTreeMap<&'static str, usize> {
        let mut counts = BTreeMap::new();
        for e in events {
            *counts.entry(e.kind.name()).or_default() += 1;
        }
        counts
    }

    #[test]
    fn the_same_seed_gives_the_same_stream() {
        let config = Config::mix(&[(Profile::OssOrg, 1), (Profile::SmallTeam, 2)]).seed(42);
        let a: Vec<Event> = sim(config.clone()).take(20_000).collect();
        let b: Vec<Event> = sim(config.clone()).take(20_000).collect();
        assert_eq!(a, b);
        let c: Vec<Event> = sim(config.seed(43)).take(20_000).collect();
        assert_ne!(a, c);
        assert_eq!(serde_json::to_string(&a[..100]).expect("json"), serde_json::to_string(&b[..100]).expect("json"));
    }

    #[test]
    fn every_profile_and_a_mix_generate_and_keep_the_rules() {
        let mut configs: Vec<Config> = Profile::ALL.iter().map(|p| Config::profile(*p).seed(5)).collect();
        configs.push(Config::mix(&[
            (Profile::Solo, 3),
            (Profile::SmallTeam, 1),
            (Profile::OssOrg, 1),
            (Profile::OssEcosystem, 1),
            (Profile::Enterprise, 1),
        ]));
        for config in configs {
            let name = format!("{:?}", config.tenants);
            let u = Universe::new(config.clone()).expect("valid");
            let events: Vec<Event> = u.clone().simulate().take(30_000).collect();
            let mut monitor = Monitor::new(&u);
            let mut board = Board::default();
            for e in &events {
                monitor.observe(e).unwrap_or_else(|v| panic!("{name}: {v}"));
                board.apply(e.status());
            }
            let counts = counts(&events);
            for kind in ["change_opened", "run_finished", "change_merged", "verdict_computed", "inbox_item", "issue_opened"] {
                assert!(counts.get(kind).copied().unwrap_or(0) > 0, "{name}: no {kind} in {counts:?}");
            }
            assert!(!board.is_empty());
        }
    }

    /// Property (tear-pbt): whatever the seed, the profile and how often things go wrong, the stream
    /// keeps mek's rules: no merge without a green verdict unless a rule allows it, every hunk
    /// covered and the people a rule asks for, stacks bottom-up, approvals dropped with changed
    /// hunks, leases that lapse on time, nothing billed or started past a limit, no machine for a
    /// fork, alerts and notifications that follow the rules; and every event is a valid status record.
    #[test]
    fn any_universe_keeps_the_rules() {
        let input =
            gens::tuple((gens::u64_range(0..=u64::MAX), gens::u64_range(0..=4), gens::u64_range(0..=100), gens::u64_range(0..=100)));
        property(input, |_cx, (seed, profile, trouble, money): (u64, u64, u64, u64)| {
            let mut config = Config::mix(&[(Profile::ALL[usize::try_from(profile).expect("0..=4")], 1), (Profile::Solo, 1)]).seed(seed);
            let p = trouble as f64 / 100.0;
            config.rates.main_break = p * 0.5;
            config.rates.batch_fail = p * 0.5;
            config.rates.ci_fail = p * 0.6;
            config.rates.flaky = p * 0.3;
            config.rates.dispute = p;
            config.rates.stack = p * 0.6;
            config.rates.claim_followed = 1.0 - p;
            config.rates.raise_granted = money as f64 / 100.0;
            config.volume.max_open_changes = 4 + (seed % 12) as u32;
            config.volume.active_repos = 3 + (seed % 20) as u32;
            config.volume.events_per_second = 2.0;
            let u = Universe::new(config).expect("valid");
            let mut monitor = Monitor::new(&u);
            for e in u.clone().simulate().take(4_000) {
                let _ = e.status();
                if let Err(v) = monitor.observe(&e) {
                    prop_assert!(false, "{v}");
                }
            }
        })
        .check();
    }

    /// Limits small enough to be hit often: work waits, raises are asked for and granted, and
    /// nothing is billed past a limit.
    #[test]
    fn limits_are_hit_raised_and_never_passed() {
        let mut config = Config::profile(Profile::SmallTeam).seed(11);
        config.limit_percent = 2;
        let u = Universe::new(config).expect("valid");
        let mut monitor = Monitor::new(&u);
        let events: Vec<Event> = u.clone().simulate().take(200_000).collect();
        for e in &events {
            monitor.observe(e).unwrap_or_else(|v| panic!("{v}"));
        }
        let counts = counts(&events);
        let missing: Vec<&str> = [
            "usage_metered",
            "limit_near",
            "limit_reached",
            "raise_requested",
            "limit_raised",
            "raise_declined",
            "job_waiting",
            "month_reset",
            "change_stale",
            "change_closed",
            "restacked",
        ]
        .into_iter()
        .filter(|k| !counts.contains_key(k))
        .collect();
        assert_eq!(missing, [] as [&str; 0], "{counts:?}");
    }

    #[test]
    fn the_twin_behaves_like_a_forge_with_cascades_and_agents_that_ask() {
        let config = Config::mix(&[(Profile::OssEcosystem, 1), (Profile::Enterprise, 1)]).seed(3);
        let mut s = sim(config);
        let events: Vec<Event> = s.by_ref().take(150_000).collect();
        let counts = counts(&events);
        let missing: Vec<&str> = [
            "main_red",
            "main_green",
            "queue_batch_failed",
            "finding_disputed",
            "review_requested",
            "claim_expired",
            "claim_renewed",
            "security_alert",
            "alert_delegated",
            "advisory_published",
            "push_refused",
            "flaky_test_named",
            "job_reused",
            "job_deferred",
            "request_received",
            "private_report_opened",
            "setting_changed",
            "burst_started",
            "provenance_recorded",
        ]
        .into_iter()
        .filter(|k| !counts.contains_key(k))
        .collect();
        assert_eq!(missing, [] as [&str; 0], "{counts:?}");
        // One cause, many events: a bad merge turns runs red, an advisory reaches many repositories.
        let mut per_cause: BTreeMap<u64, usize> = BTreeMap::new();
        let mut kinds: BTreeMap<u64, CauseKind> = BTreeMap::new();
        for e in &events {
            *per_cause.entry(e.truth.cause.0).or_default() += 1;
            if let EventKind::CauseOpened { cause, kind } = e.kind {
                kinds.insert(cause.0, kind);
            }
        }
        let biggest = |want: fn(&CauseKind) -> bool| {
            kinds.iter().filter(|(_, k)| want(k)).map(|(c, _)| per_cause.get(c).copied().unwrap_or(0)).max().unwrap_or(0)
        };
        assert!(biggest(|k| matches!(k, CauseKind::BadMerge { .. })) >= 20, "a bad merge folds many events");
        assert!(biggest(|k| matches!(k, CauseKind::Cve { .. })) >= 10, "an advisory folds many events");
        assert!(events.iter().any(|e| matches!(e.kind, EventKind::Terminal { state: Terminal::Blocked(BlockKind::Permission), .. })));
        assert!(events.iter().any(|e| e.truth.needed.is_some_and(|n| n.decision == Decision::AnswerAgent)));

        let repo = s.active()[0];
        assert_ne!(Forge::runs(&s, repo, 10).len(), 0);
        let job = Forge::runs(&s, repo, 50).into_iter().flat_map(|r| r.jobs).find(|j| j.outcome.is_some()).expect("a finished job");
        assert!(Forge::log(&s, repo, job.id).expect("a log").contains(job.name));
        assert!(Forge::main_health(&s, repo).is_some());
        let person = s.universe().repository(repo).expect("repo").owner();
        assert!(Forge::inbox(&s, person, 5).len() <= 5);
        assert!(Forge::billing(&s, crate::universe::TenantId(repo.tenant)).is_some());
        if let Some(c) = Forge::open_changes(&s, repo).into_iter().find(|c| !c.queued) {
            assert!(Forge::rerun(&mut s, c.id));
            let run = Forge::change(&s, c.id).and_then(|c| c.run).expect("a run");
            assert!(Forge::cancel(&mut s, run));
        }
    }

    /// The ground truth scores folds: raw activity shows many items per decision; folding by cause
    /// on mek's own signals shows about one, and catches what needed the person.
    #[test]
    fn folding_by_cause_beats_the_raw_feed() {
        let config = Config::mix(&[(Profile::SmallTeam, 1), (Profile::OssOrg, 1)]).seed(8);
        let raw = score(&mut RawFeed, sim(config.clone()).take(40_000));
        let folded = score(&mut ByCause::default(), sim(config).take(40_000));
        assert!(raw.needed > 0 && raw.needed == folded.needed);
        assert!(raw.shown_per_decision > 10.0 * folded.shown_per_decision, "{raw:?} vs {folded:?}");
        assert!(folded.precision > raw.precision, "{raw:?} vs {folded:?}");
        assert!(folded.recall >= 0.9, "{folded:?}");
        assert!(raw.recall >= folded.recall);
    }

    #[test]
    fn a_person_streams_only_their_own_events() {
        let s = sim(Config::profile(Profile::SmallTeam).seed(2));
        let repo = s.active()[0];
        let owner = s.universe().repository(repo).expect("repo").owner();
        let mine: Vec<Event> = s.for_person(owner).take(3_000).collect();
        assert_eq!(mine.len(), 3_000);
        assert!(mine.iter().all(|e| e.truth.person == Some(owner)));
        assert!(mine.iter().any(|e| matches!(e.kind, EventKind::InboxItem { kind: InboxKind::NeedsYou(_), .. })));
    }

    /// An item that says main needs you names the red repository and the merge that turned it red
    /// itself, so a reader links it to that main without the ground truth.
    #[test]
    fn an_approve_names_the_change_its_review_was_asked_on() {
        let s = sim(Config::profile(Profile::Solo).seed(3));
        let mut asked = BTreeMap::new();
        let mut seen = 0;
        let mut shared: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for e in s.take(300_000) {
            match e.kind {
                EventKind::ReviewRequested { change, .. } => {
                    asked.insert(e.truth.cause, change);
                    let changes = shared.entry(e.truth.cause).or_default();
                    if !changes.contains(&change) {
                        changes.push(change);
                    }
                }
                EventKind::InboxItem { kind: InboxKind::NeedsYou(Decision::Approve), subject, .. } => {
                    // The last review asked on the cause is the one this item is for.
                    let change = asked[&e.truth.cause];
                    assert_eq!(subject.change, Some(change), "{e:?}");
                    assert!(subject.repo.is_some(), "{e:?}");
                    seen += 1;
                }
                _ => {}
            }
        }
        assert!(seen > 0, "reviews are asked");
        assert!(shared.values().any(|c| c.len() > 1), "stacked changes share a cause");
    }

    #[test]
    fn a_main_red_item_shows_its_repository_and_merge() {
        let s = sim(Config::profile(Profile::Solo).seed(3));
        let mut reds = BTreeMap::new();
        let mut seen = 0;
        for e in s.take(20_000) {
            match e.kind {
                EventKind::MainRed { repo, by_change, .. } => {
                    reds.insert(e.truth.cause, (repo, by_change));
                }
                EventKind::InboxItem { kind: InboxKind::NeedsYou(Decision::MainRed), subject, .. } => {
                    let (repo, change) = reds[&e.truth.cause];
                    assert_eq!((subject.repo, subject.change), (Some(repo), Some(change)), "{e:?}");
                    assert!(e.status().title.contains(&format!("in r{} #{}", repo.n, change.0)), "{}", e.status().title);
                    seen += 1;
                }
                _ => {}
            }
        }
        assert!(seen > 0, "main turns red and needs its owner");
    }

    /// Volume: a million events from a large mixed universe, with live state that stays bounded.
    #[test]
    fn a_million_events_stream_in_bounded_memory() {
        let config = Config::mix(&[
            (Profile::Enterprise, 2),
            (Profile::OssEcosystem, 1),
            (Profile::OssOrg, 3),
            (Profile::SmallTeam, 10),
            (Profile::Solo, 50),
        ])
        .level(Level::High)
        .seed(1);
        let volume = config.volume.clone();
        let started = mek_core::clock::Clock::now(&mek_core::clock::System);
        let mut s = sim(config);
        let mut peak = Footprint::default();
        let mut first_half = 0;
        for i in 0..1_000_000u32 {
            s.next().expect("endless");
            if i % 10_000 == 0 {
                let f = s.footprint();
                if f.total() > peak.total() {
                    peak = f;
                }
                if i == 500_000 {
                    first_half = peak.total();
                }
            }
        }
        let elapsed = mek_core::clock::Clock::now(&mek_core::clock::System) - started;
        let active = volume.active_repos as usize;
        let changes = active * volume.max_open_changes as usize;
        assert!(peak.repos <= active, "{peak:?}");
        assert!(peak.changes <= changes, "{peak:?}");
        assert!(peak.issues <= active * volume.max_open_issues as usize, "{peak:?}");
        assert!(peak.inbox <= volume.inbox_window as usize, "{peak:?}");
        assert!(peak.jobs <= changes * 12, "{peak:?}");
        assert!(peak.total() < first_half * 2 + 10_000, "live state keeps growing: {first_half} then {peak:?}");
        // Wall time only as a generous cap (docs/timing-tests.md).
        assert!(elapsed.as_secs() < 120, "{elapsed:?}");
    }

    /// A longer search for broken rules, by hand:
    /// `cargo test -p mek-fake --release --lib -- --ignored soak --nocapture`.
    #[test]
    #[ignore = "minutes, not seconds"]
    fn soak() {
        for seed in 0..200u64 {
            for (i, p) in Profile::ALL.iter().enumerate() {
                let mut config = Config::mix(&[(*p, 1), (Profile::Solo, 2)]).seed(seed * 7 + i as u64);
                config.limit_percent = 1 + u32::try_from(seed % 100).expect("small");
                config.rates.main_break = (seed % 10) as f64 / 20.0;
                config.rates.batch_fail = (seed % 7) as f64 / 10.0;
                config.volume.max_open_changes = 2 + u32::try_from(seed % 30).expect("small");
                let u = Universe::new(config).expect("valid");
                let mut monitor = Monitor::new(&u);
                for e in u.clone().simulate().take(30_000) {
                    monitor.observe(&e).unwrap_or_else(|v| panic!("seed {seed}, {p:?}: {v}"));
                }
            }
        }
    }

    /// Throughput, by hand: `cargo test -p mek-fake --release --lib -- --ignored throughput --nocapture`.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn throughput() {
        for (name, config) in [
            ("medium small-team", Config::profile(Profile::SmallTeam).level(Level::Medium)),
            (
                "high mix",
                Config::mix(&[(Profile::Enterprise, 2), (Profile::OssEcosystem, 1), (Profile::OssOrg, 3), (Profile::Solo, 50)])
                    .level(Level::High),
            ),
            ("ridiculous enterprise", Config::profile(Profile::Enterprise).level(Level::Ridiculous)),
        ] {
            let clock = mek_core::clock::System;
            let setup = mek_core::clock::Clock::now(&clock);
            let mut s = sim(config);
            let ready = mek_core::clock::Clock::now(&clock);
            let n = 2_000_000u32;
            let mut kinds: BTreeMap<&'static str, u32> = BTreeMap::new();
            for _ in 0..n {
                if let Some(e) = s.next() {
                    *kinds.entry(e.kind.name()).or_default() += 1;
                }
            }
            let done = mek_core::clock::Clock::now(&clock);
            let secs = (done - ready).as_secs_f64();
            println!(
                "{name}: setup {:?}, {n} events in {secs:.2}s = {:.0} events/s, {:.1} simulated hours, footprint {}",
                ready - setup,
                f64::from(n) / secs,
                (s.now_ms() - s.universe().config().start_unix * 1000) as f64 / 3.6e6,
                s.footprint().total()
            );
            let mut top: Vec<_> = kinds.into_iter().collect();
            top.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
            println!("  {top:?}");
        }
    }
}

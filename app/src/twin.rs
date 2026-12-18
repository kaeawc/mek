//! The live feed's source until mek's server pushes its records: mek-fake's digital twin of the
//! forge, seeded, as the status records the server will send (`mek_fake::status`).
//!
//! One solo developer's tenant, the primary persona alone: everything in it routes to you. The
//! first pull brings what happened in the hours you were away; after that the world moves `SPEED`
//! times faster than the screen. Each event becomes the record its path names, under its
//! repository's name, so a change's runs fold under the change. Three things are the app's to add:
//!
//! - A red main that waits on you. The twin's inbox item says main needs you, and names the
//!   repository it is about; the record at `<repo>/main` turns `blocked` until main is green
//!   again, so "needs you" is still exactly the blocked records.
//! - The first error. A run's first failing line, and for a red main the first line that fails on
//!   main, is the record's message.
//! - Leaving. A merged change stays `LANDED_FOR` in simulated time, then leaves with its runs, as a
//!   closed one does at once; a change shows its latest run; a one-off notice leaves after
//!   `NOTICE_FOR`. What left is forgotten here too, so a day on screen stays bounded.
//!
//! What a fold must not see stays out: the twin's ground truth (`Event::truth`) is not read here.

use std::collections::{HashMap, VecDeque};

use mek_fake::event::{ChangeId, Decision, InboxKind, Outcome, RunId};
use mek_fake::status::{BlockKind, State as Proto};
use mek_fake::universe::RepoId;
use mek_fake::{Config, Event, EventKind, Profile, Simulation, Universe};

use crate::activity::{Kind, Record, Status};
use crate::live::{Source, Update};

/// Simulated seconds that pass per second on screen.
pub const SPEED: f64 = 30.0;

/// The hours you were away: the first pull brings them.
pub const AWAY_HOURS: u64 = 3;

/// The app's seed: its solo developer comes back to a red main that waits on them, with its first
/// error.
pub const SEED: u64 = 3;

/// Events one pull applies at most, so a long hidden tab doesn't flood one frame: the rest arrive
/// over the next pulls. Enough for the hours away to come in the first.
pub const MAX_PULL: usize = 2_000;

/// How long a merged change stays in the feed, in simulated milliseconds, before it leaves with
/// its runs: an hour, two minutes on screen.
pub const LANDED_FOR: u64 = 3_600_000;

/// How long a one-off notice (a refused push, a published advisory) stays, in simulated
/// milliseconds: a day, 48 minutes on screen. Nothing else ever clears one.
pub const NOTICE_FOR: u64 = 24 * 3_600_000;

/// mek-fake's stream, as the app's records.
pub struct Twin {
    sim: Simulation,
    /// Where simulated time stood when you came back.
    back_ms: u64,
    /// The next event, once it is due.
    next: Option<Event>,
    /// How many events the last pull applied.
    last: usize,
    repos: HashMap<RepoId, String>,
    /// Open changes, and merged ones until they leave.
    changes: HashMap<ChangeId, RepoId>,
    /// Runs that haven't finished.
    runs: HashMap<RunId, (RepoId, ChangeId)>,
    /// Each change's latest run: a change shows that one, and an earlier run leaves when the next
    /// starts.
    latest: HashMap<ChangeId, RunId>,
    first_error: HashMap<RunId, String>,
    /// The record at each repository's `main`.
    mains: HashMap<RepoId, Record>,
    /// Merged changes, oldest first, with when they merged.
    landed: VecDeque<(u64, ChangeId)>,
    /// One-off notices, oldest first, with when they came.
    notices: VecDeque<(u64, String)>,
}

impl Twin {
    /// The solo tenant of `seed`.
    pub fn new(seed: u64) -> Twin {
        let universe = Universe::new(Config::profile(Profile::Solo).seed(seed)).unwrap_or_else(|e| unreachable!("a preset is valid: {e}"));
        let sim = universe.simulate();
        let back_ms = sim.now_ms().saturating_add(AWAY_HOURS * 3_600_000);
        Twin {
            sim,
            back_ms,
            next: None,
            last: 0,
            repos: HashMap::new(),
            changes: HashMap::new(),
            runs: HashMap::new(),
            latest: HashMap::new(),
            first_error: HashMap::new(),
            mains: HashMap::new(),
            landed: VecDeque::new(),
            notices: VecDeque::new(),
        }
    }

    /// How many entries the twin's maps and queues hold: what the feed shows, and no more.
    pub fn held(&self) -> usize {
        self.changes.len() + self.runs.len() + self.latest.len() + self.first_error.len() + self.landed.len() + self.notices.len()
    }

    fn repo(&mut self, repo: RepoId) -> String {
        let sim = &self.sim;
        self.repos.entry(repo).or_insert_with(|| sim.universe().repository(repo).map_or_else(|| format!("r{}", repo.n), |r| r.name)).clone()
    }

    fn main_id(&mut self, repo: RepoId) -> String {
        format!("{}/main", self.repo(repo))
    }

    /// Change `change` leaves: its record and its runs go from the feed, and from here.
    fn leave(&mut self, change: ChangeId) -> Option<Update> {
        let repo = self.changes.remove(&change)?;
        self.latest.remove(&change);
        self.runs.retain(|_, (_, c)| *c != change);
        let runs = &self.runs;
        self.first_error.retain(|run, _| runs.contains_key(run));
        Some(Update::Clear(format!("{}/cr/{}", self.repo(repo), change.0)))
    }

    /// The merged changes and notices whose time in the feed is over by `at_ms`, leaving.
    fn leave_landed(&mut self, at_ms: u64) -> Vec<Update> {
        let mut out = Vec::new();
        while let Some(&(merged, change)) = self.landed.front() {
            if merged.saturating_add(LANDED_FOR) > at_ms {
                break;
            }
            self.landed.pop_front();
            out.extend(self.leave(change));
        }
        while self.notices.front().is_some_and(|(came, _)| came.saturating_add(NOTICE_FOR) <= at_ms) {
            out.extend(self.notices.pop_front().map(|(_, path)| Update::Clear(path)));
        }
        out
    }

    /// The reports one event makes: none, one, or the red main it changes, after the merged
    /// changes whose time is over leave.
    fn translate(&mut self, e: &Event) -> Vec<Update> {
        let mut out = self.leave_landed(e.at_ms);
        match &e.kind {
            EventKind::ChangeOpened { repo, change, .. } => {
                self.changes.insert(*change, *repo);
            }
            EventKind::ChangeMerged { change, .. } => self.landed.push_back((e.at_ms, *change)),
            EventKind::ChangeClosed { change, .. } => {
                out.extend(self.leave(*change));
                return out;
            }
            EventKind::RunStarted { repo, run, change, .. } => {
                if self.changes.contains_key(change) {
                    self.runs.insert(*run, (*repo, *change));
                    if let Some(earlier) = self.latest.insert(*change, *run) {
                        self.runs.remove(&earlier);
                        self.first_error.remove(&earlier);
                        out.push(Update::Clear(format!("{}/cr/{}/run/{}", self.repo(*repo), change.0, earlier.0)));
                    }
                }
            }
            EventKind::JobFinished { run, name, outcome: Outcome::Flaky { test }, .. } => {
                if self.runs.contains_key(run) {
                    let line = format!("{name}: test {test} failed, and passed on the same inputs before");
                    self.first_error.entry(*run).or_insert(line);
                }
                return out;
            }
            EventKind::JobFinished { run, name, outcome: Outcome::Failed(f), .. } => {
                let Some(&(repo, _)) = self.runs.get(run) else { return out };
                let line = format!("{name}: {}", f.excerpt);
                self.first_error.entry(*run).or_insert_with(|| line.clone());
                if f.on_main
                    && let Some(main) = self.mains.get_mut(&repo)
                    && matches!(main.state, Status::Blocked | Status::Error)
                    && main.msg.is_none()
                {
                    *main = main.clone().msg(&line);
                    out.push(Update::Put(main.clone()));
                }
                return out;
            }
            EventKind::MainRed { repo, .. } => {
                let r = Record::new(&self.main_id(*repo), "mek", Status::Error).title(&e.status().title);
                self.mains.insert(*repo, r.clone());
                out.push(Update::Put(r));
                return out;
            }
            EventKind::MainGreen { repo, .. } => {
                let r = Record::new(&self.main_id(*repo), "mek", Status::Done).title("main green");
                self.mains.insert(*repo, r.clone());
                out.push(Update::Put(r));
                return out;
            }
            EventKind::InboxItem { kind: InboxKind::NeedsYou(Decision::MainRed), subject, .. } => {
                // The item names the repository whose main it is about, as the server's does.
                let Some(main) = subject.repo.and_then(|repo| self.mains.get_mut(&repo)) else { return out };
                if main.state == Status::Error {
                    main.state = Status::Blocked;
                    main.kind = Some(Kind::Question);
                    out.push(Update::Put(main.clone()));
                }
                return out;
            }
            _ => {}
        }
        out.extend(self.record(e));
        out
    }

    /// The event's own record, under its repository; `None` for what no surface shows: a job
    /// (its run carries its first error), a cause, an inbox item (its subject is the record),
    /// metering, and anything of a change that left.
    fn record(&mut self, e: &Event) -> Option<Update> {
        let s = e.status();
        let path = s.id.as_str();
        // `t<n>/`: a solo universe has one tenant.
        let rest = path.split_once('/').map_or(path, |(_, r)| r);
        let segs: Vec<&str> = rest.split('/').collect();
        let id = match segs.as_slice() {
            ["cr", n] => {
                let repo = *self.changes.get(&ChangeId(n.parse().ok()?))?;
                format!("{}/cr/{n}", self.repo(repo))
            }
            ["run", n] => {
                let run = RunId(n.parse().ok()?);
                let (repo, change) = *self.runs.get(&run)?;
                if matches!(e.kind, EventKind::RunFinished { .. }) {
                    self.runs.remove(&run);
                }
                format!("{}/cr/{}/run/{n}", self.repo(repo), change.0)
            }
            ["run", ..] | ["cause", ..] | ["inbox", ..] | ["main", ..] | ["billing", "usage"] => return None,
            ["advisory" | "push", _] => {
                self.notices.push_back((e.at_ms, rest.to_owned()));
                rest.to_owned()
            }
            _ => rest.to_owned(),
        };
        let app = match &e.kind {
            EventKind::Terminal { agent, .. } => self.sim.universe().agent(*agent).map_or_else(|| "agent".to_owned(), |a| a.name),
            _ => "mek".to_owned(),
        };
        let state = match s.state {
            Proto::Clear => return Some(Update::Clear(id)),
            Proto::Idle => Status::Idle,
            Proto::Working => Status::Working,
            Proto::Blocked => Status::Blocked,
            Proto::Done => Status::Done,
            Proto::Error => Status::Error,
        };
        let mut r = Record::new(&id, &app, state).title(&s.title);
        r.kind = s.kind.map(|k| match k {
            BlockKind::Permission => Kind::Permission,
            BlockKind::Question => Kind::Question,
            BlockKind::Auth => Kind::Auth,
        });
        r.progress = s.progress;
        if let EventKind::RunFinished { run, .. } = &e.kind
            && let Some(line) = self.first_error.remove(run)
            && state == Status::Error
        {
            r = r.msg(&line);
        }
        Some(Update::Put(r))
    }
}

impl Source for Twin {
    /// The reports of the events due by `now`, at most `MAX_PULL` events' worth: what is due
    /// beyond that comes in the next pulls.
    fn pull(&mut self, now: f64) -> Vec<Update> {
        let ahead = (now.max(0.0) * SPEED * 1000.0) as u64;
        let until = self.back_ms.saturating_add(ahead);
        let mut out = Vec::new();
        self.last = 0;
        while self.last < MAX_PULL {
            let Some(e) = self.next.take().or_else(|| self.sim.next()) else { break };
            if e.at_ms > until {
                self.next = Some(e);
                break;
            }
            self.last += 1;
            out.extend(self.translate(&e));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::Feed;

    fn feed(seed: u64, now: f64) -> Feed {
        let mut f = Feed::default();
        f.apply_all(Twin::new(seed).pull(now));
        f
    }

    #[test]
    fn coming_back_shows_a_red_main_with_its_first_error() {
        let f = feed(SEED, 0.0);
        let main = f.decisions().into_iter().find(|r| r.id.ends_with("/main")).expect("a red main waits on you");
        assert_eq!(main.kind, Some(Kind::Question));
        assert!(main.title.as_deref().is_some_and(|t| t.starts_with("main red after #")), "{main:?}");
        let first = main.msg.as_deref().expect("its first error");
        assert!(first.contains(": "), "the job and its line: {first}");
    }

    #[test]
    fn the_twin_is_deterministic_and_moves_with_the_screen() {
        let run = |seed| {
            let mut t = Twin::new(seed);
            (0..5).flat_map(|n| t.pull(f64::from(n))).collect::<Vec<_>>()
        };
        assert_eq!(run(SEED), run(SEED));
        assert_ne!(run(SEED), run(SEED + 1));
        let mut t = Twin::new(SEED);
        assert!(!t.pull(0.0).is_empty(), "the hours away come at once");
        assert!(t.last < MAX_PULL, "in one pull, under the cap: {}", t.last);
        assert!(t.pull(0.0).is_empty(), "nothing more until the screen's time moves");
        let later: usize = (1..=60).map(|n| t.pull(f64::from(n)).len()).sum();
        assert!(later > 0, "a minute on screen is half an hour in the twin");
    }

    #[test]
    fn only_records_a_surface_shows_and_none_with_ground_truth() {
        let f = feed(SEED, 120.0);
        assert!(!f.records.is_empty());
        for r in &f.records {
            for hidden in ["cause/", "inbox/", "billing/usage", "t0/"] {
                assert!(!r.id.starts_with(hidden) && !r.id.contains(&format!("/{hidden}")), "{}", r.id);
            }
            assert!(!r.msg.as_deref().unwrap_or("").contains("needs a decision"), "no ground truth in {r:?}");
            if r.id.contains("/run/") {
                assert!(r.id.split('/').count() == 5, "a run is under its change: {}", r.id);
            }
        }
        let red_runs: Vec<_> = f.records.iter().filter(|r| r.id.contains("/run/") && r.state == Status::Error).collect();
        assert!(!red_runs.is_empty() && red_runs.iter().all(|r| r.msg.is_some()), "a red run says its first error");
        assert!(!include_str!("twin.rs").contains(concat!("e.", "truth")), "the twin reads no ground truth");
    }

    #[test]
    fn a_closed_change_leaves_with_its_runs() {
        let mut f = Feed::default();
        f.apply_all(vec![Record::new("ledger/cr/4", "mek", Status::Blocked), Record::new("ledger/cr/4/run/9", "mek", Status::Error)]);
        f.apply_all(vec![Update::Clear("ledger/cr/4".into())]);
        assert!(f.records.is_empty());
    }

    /// main's health is main's, not the change runs': the share of repositories whose main is
    /// green, red exactly while some `<repo>/main` is, following mek-fake's main red and green.
    #[test]
    fn main_health_follows_the_twins_main_not_its_change_runs() {
        let mut t = Twin::new(SEED);
        let mut f = Feed::default();
        let (mut red, mut green) = (0, 0);
        // Six hours on screen, every 30 seconds: seed 3's three mains are first all green after
        // four and a half.
        for n in 0..=720 {
            let n = n * 30;
            if !f.apply_all(t.pull(f64::from(n))) {
                continue;
            }
            let mains: Vec<_> = f.records.iter().filter(|r| r.id.ends_with("/main")).collect();
            let ok = mains.iter().filter(|r| r.state == Status::Done).count();
            let want = if mains.is_empty() { 1.0 } else { ok as f32 / mains.len() as f32 };
            assert_eq!(f.series.health.last().copied(), Some(want), "at {n} s");
            assert_eq!(f.main_red(), ok < mains.len(), "at {n} s");
            if f.main_red() {
                red += 1;
            } else {
                green += 1;
            }
        }
        assert!(red > 0 && green > 0, "main goes red and green again: {red} red, {green} green");
    }

    /// A long hidden tab: ten hours later, no pull applies more than `MAX_PULL` events, and the
    /// twin catches up over the next pulls.
    #[test]
    fn a_ten_hour_gap_comes_in_capped_pulls() {
        let mut t = Twin::new(SEED);
        let _ = t.pull(0.0);
        let later = 10.0 * 3600.0;
        let until = t.back_ms + (later * SPEED * 1000.0) as u64;
        let mut pulls = 0;
        let mut events = 0;
        loop {
            let _ = t.pull(later);
            pulls += 1;
            events += t.last;
            assert!(t.last <= MAX_PULL, "pull {pulls} applied {}", t.last);
            if t.last < MAX_PULL {
                break;
            }
            assert!(pulls < 10_000, "it catches up");
        }
        assert!(pulls > 2, "ten hours ({events} events) came in more than one pull: {pulls}");
        assert!(t.next.as_ref().is_some_and(|e| e.at_ms > until), "caught up to the screen");
        assert_eq!(t.pull(later), Vec::new(), "and nothing is left");
    }

    /// A day on screen: merged changes leave with their runs, a change keeps only its latest run,
    /// notices leave after a day, and the feed and the twin stay under `BOUND` (seed 3 levels off
    /// near 430 records and 230 entries, measured 2026-12-17 with this test).
    #[test]
    fn a_day_on_screen_stays_bounded() {
        const BOUND: usize = 500;
        let mut t = Twin::new(SEED);
        let mut f = Feed::default();
        let (mut most, mut left) = (0, 0);
        for n in 0..=(24 * 3600 / 30) {
            let us = t.pull(f64::from(n * 30));
            left += us.iter().filter(|u| matches!(u, Update::Clear(p) if p.contains("/cr/"))).count();
            f.apply_all(us);
            most = most.max(f.records.len());
        }
        assert!(left > 0, "merged changes leave");
        assert!(most < BOUND, "the feed peaks at {most} records");
        assert!(t.held() < BOUND, "the twin holds {}", t.held());
    }
}

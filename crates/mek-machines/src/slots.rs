//! Warm slots: for a repository the operator names, a few machines that are stopped, not destroyed, between
//! jobs, each with a volume of its own that keeps the repository's build (`CARGO_HOME`, `CARGO_TARGET_DIR`,
//! `RUSTUP_HOME`), as a Mac runner's slot does ([#162](https://github.com/tinkworks/mek/issues/162), the owner's
//! choice of 2026-12-19 over forking main's volume for each job: Fly takes about 18 s to fork a used volume and
//! reads it over the network until it is whole).
//!
//! Only the repositories in `MEK_MACHINE_SLOTS` get one, so what one job leaves is read by a later job of the
//! same repository and no other. A job gets a free slot or, when every slot is busy, a clean machine, unless it
//! would outgrow one's disk: that job waits for a slot ([`Slots::take_waiting`]). This module is the plan and who holds which slot; [`crate::FlyProvider`] makes the volumes
//! and machines.
#![deny(clippy::arithmetic_side_effects)]

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

use crate::money::Cents;

/// Where a slot's volume is mounted: `mek job` reads it as `MEK_JOB_CACHE`.
pub const MOUNT: &str = "/cache";

/// The metadata key that names a machine's slot.
pub const SLOT_KEY: &str = "mek_slot";

/// Fly's price for a volume, per GB and 30 days: $0.15 (docs/design.md, "What Fly bills").
pub const CENTS_PER_GB_MONTH: u64 = 15;

/// The most slots one repository gets, and the largest volume.
pub const MAX_COUNT: u8 = 16;
pub const MAX_GB: u32 = 500;

/// A repository's slots: how many, and each one's volume in GB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub count: u8,
    pub gb: u32,
}

/// `MEK_MACHINE_SLOTS`: `owner/name=count:gb`, comma-separated, such as `auto-mobile-oss/simee=2:100`.
///
/// # Errors
/// The entry that isn't one, or a count or size out of range.
pub fn parse(s: &str) -> Result<BTreeMap<String, Plan>, String> {
    let mut plans = BTreeMap::new();
    for entry in s.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let bad = || format!("{entry:?} isn't owner/name=count:gb");
        let (repo, plan) = entry.split_once('=').ok_or_else(bad)?;
        let (count, gb) = plan.split_once(':').ok_or_else(bad)?;
        let (count, gb): (u8, u32) = (count.trim().parse().map_err(|_| bad())?, gb.trim().parse().map_err(|_| bad())?);
        let repo = repo.trim();
        let named = repo.split_once('/').is_some_and(|(o, n)| {
            [o, n].iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)))
        });
        if !named {
            return Err(bad());
        }
        if !(1..=MAX_COUNT).contains(&count) || !(1..=MAX_GB).contains(&gb) {
            return Err(format!("{entry:?}: 1 to {MAX_COUNT} slots of 1 to {MAX_GB} GB"));
        }
        plans.insert(repo.to_ascii_lowercase(), Plan { count, gb });
    }
    Ok(plans)
}

/// `MEK_BOXES`: `owner/name=gb`, comma-separated, such as `auto-mobile-oss/simee=100`: the repositories with a box
/// (#277), one slot each with a volume of `gb` GB.
///
/// # Errors
/// The entry that isn't one, or a size out of range.
pub fn parse_boxes(s: &str) -> Result<BTreeMap<String, u32>, String> {
    let mut boxes = BTreeMap::new();
    for entry in s.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let (repo, gb) = entry.split_once('=').ok_or_else(|| format!("{entry:?} isn't owner/name=gb"))?;
        let plans =
            parse(&format!("{}=1:{}", repo.trim(), gb.trim())).map_err(|_| format!("{entry:?} isn't owner/name=gb, 1 to {MAX_GB} GB"))?;
        boxes.extend(plans.into_iter().map(|(repo, plan)| (repo, plan.gb)));
    }
    Ok(boxes)
}

/// The slot plans of `boxes` ([`parse_boxes`]): one slot each, keyed `box:<owner>/<name>`, so a box's slot is never a
/// CI job's, and [`monthly`] of `box:<owner>` is what the owner's boxes' volumes cost.
#[must_use]
pub fn box_plans(boxes: &BTreeMap<String, u32>) -> BTreeMap<String, Plan> {
    boxes.iter().map(|(repo, gb)| (format!("box:{repo}"), Plan { count: 1, gb: *gb })).collect()
}

/// What `tenant`'s slots cost in 30 days, whether they run or not: their volumes.
pub fn monthly(plans: &BTreeMap<String, Plan>, tenant: &str) -> Cents {
    let gb: u64 = plans
        .iter()
        .filter(|(repo, _)| repo.split_once('/').is_some_and(|(owner, _)| owner.eq_ignore_ascii_case(tenant)))
        .map(|(_, plan)| u64::from(plan.count).saturating_mul(u64::from(plan.gb)))
        .fold(0, u64::saturating_add);
    Cents(gb.saturating_mul(CENTS_PER_GB_MONTH))
}

/// A slot's name, in its machine's metadata and its volume's name: `<12 hex of the repository's SHA-256>_<n>`. A
/// Fly volume's name is at most 30 lowercase letters, digits and `_`, so the repository is hashed.
#[must_use]
pub fn name(repo: &str, n: u8) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, repo.to_ascii_lowercase().as_bytes());
    let hex: String = digest.as_ref().iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("{hex}_{n}")
}

/// The volume of slot `name`.
#[must_use]
pub fn volume(name: &str) -> String {
    format!("mek_{name}")
}

/// One slot as held in memory: whether a job has it, and its machine once known.
#[derive(Clone, Debug, Default)]
struct Held {
    busy: bool,
    machine: Option<String>,
    /// The kind of job it last took ([`crate::provider::Pool::kind`]): its target directory is warm for that.
    last: Option<String>,
}

/// A slot a job holds: give it back with [`Slots::release`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Taken {
    pub repo: String,
    pub n: u8,
    pub gb: u32,
    /// Its machine, when mek has seen it in this process.
    pub machine: Option<String>,
}

impl Taken {
    /// Its name ([`name`]).
    #[must_use]
    pub fn name(&self) -> String {
        name(&self.repo, self.n)
    }
}

/// The slots of every repository with a plan, and which are held. Who holds a slot is known only to this
/// process: after a restart a slot's machine is found again by its name, and one still running is busy.
#[derive(Debug, Default)]
pub struct Slots {
    plans: BTreeMap<String, Plan>,
    held: Mutex<BTreeMap<String, Vec<Held>>>,
    /// Told whenever a slot is freed, for the jobs that wait for one.
    freed: tokio::sync::Notify,
    /// How long each repository's last jobs took to get a slot, newest last: at most [`ACQUIRED_KEPT`].
    acquired: Mutex<BTreeMap<String, VecDeque<Duration>>>,
}

/// How many of a repository's last slot acquisitions [`Slots::patience`] reads.
pub const ACQUIRED_KEPT: usize = 100;

/// What a build waits on top of the 90th percentile of the last acquisitions (the owner's floor, 2026-12-19).
pub const PATIENCE_MARGIN: Duration = Duration::from_secs(1);

impl Slots {
    #[must_use]
    pub fn new(plans: BTreeMap<String, Plan>) -> Self {
        let held = plans.iter().map(|(repo, plan)| (repo.clone(), vec![Held::default(); usize::from(plan.count)])).collect();
        Slots { plans, held: Mutex::new(held), freed: tokio::sync::Notify::new(), acquired: Mutex::new(BTreeMap::new()) }
    }

    /// The plans.
    #[must_use]
    pub fn plans(&self) -> &BTreeMap<String, Plan> {
        &self.plans
    }

    /// A free slot of `repo`, now held, or `None` when it has none or all are busy.
    pub fn take(&self, repo: &str) -> Option<Taken> {
        self.take_for(repo, "")
    }

    /// A free slot of `repo` for a job of `kind`, now held: the one that last took a job of that kind when it is
    /// free (its build is warm for the same target and features), else one that has taken none, else any.
    pub fn take_for(&self, repo: &str, kind: &str) -> Option<Taken> {
        let repo = repo.to_ascii_lowercase();
        let gb = self.plans.get(&repo)?.gb;
        let mut held = mek_core::clock::lock(&self.held);
        let slots = held.get_mut(&repo)?;
        let rank = |s: &Held| match s.last.as_deref() {
            Some(last) if !kind.is_empty() && last == kind => 0,
            None => 1,
            Some(_) => 2,
        };
        let (n, slot) = slots.iter_mut().enumerate().filter(|(_, s)| !s.busy).min_by_key(|(n, s)| (rank(s), *n))?;
        slot.busy = true;
        if !kind.is_empty() {
            slot.last = Some(kind.to_owned());
        }
        Some(Taken { repo, n: u8::try_from(n).ok()?, gb, machine: slot.machine.clone() })
    }

    /// A free slot of `repo`, now held, waiting for one to be freed while all are busy; `None` at once when it
    /// has none.
    pub async fn take_waiting(&self, repo: &str) -> Option<Taken> {
        self.take_waiting_for(repo, "").await
    }

    /// [`Slots::take_waiting`] for a job of `kind` ([`Slots::take_for`]).
    pub async fn take_waiting_for(&self, repo: &str, kind: &str) -> Option<Taken> {
        if !self.plans.contains_key(&repo.to_ascii_lowercase()) {
            return None;
        }
        loop {
            // Made before the look, so a release between the two still wakes it.
            let freed = self.freed.notified();
            if let Some(taken) = self.take_for(repo, kind) {
                return Some(taken);
            }
            freed.await;
        }
    }

    /// Notes that a job of `repo` got a slot after `waited` (zero when one was free).
    pub fn acquired(&self, repo: &str, waited: Duration) {
        let mut acquired = mek_core::clock::lock(&self.acquired);
        let last = acquired.entry(repo.to_ascii_lowercase()).or_default();
        if last.len() >= ACQUIRED_KEPT {
            last.pop_front();
        }
        last.push_back(waited);
    }

    /// How long a build of `repo` waits for a busy slot before it takes a clean machine: [`PATIENCE_MARGIN`] over
    /// the 90th percentile of its last acquisitions, so a clean machine starts as soon as a warm one is unlikely to
    /// come in time; never more than `cap` (what a cold build costs), and `cap` before any acquisition is seen. A
    /// job that gave up waiting is no acquisition: what it would have waited is unknown.
    #[must_use]
    pub fn patience(&self, repo: &str, cap: Duration) -> Duration {
        let acquired = mek_core::clock::lock(&self.acquired);
        let Some(last) = acquired.get(&repo.to_ascii_lowercase()).filter(|l| !l.is_empty()) else { return cap };
        let mut sorted: Vec<Duration> = last.iter().copied().collect();
        sorted.sort_unstable();
        // The nearest-rank 90th percentile: the smallest wait at least 90% of them are no longer than.
        let rank = sorted.len().saturating_mul(9).div_ceil(10).saturating_sub(1);
        let p90 = sorted.get(rank).copied().unwrap_or_default();
        p90.saturating_add(PATIENCE_MARGIN).min(cap)
    }

    /// Remembers `taken`'s machine.
    pub fn placed(&self, taken: &Taken, machine: &str) {
        if let Some(slot) = mek_core::clock::lock(&self.held).get_mut(&taken.repo).and_then(|s| s.get_mut(usize::from(taken.n))) {
            slot.machine = Some(machine.to_owned());
        }
    }

    /// Frees `taken`; `forget` drops its machine too, so the next job looks it up again.
    pub fn release(&self, taken: &Taken, forget: bool) {
        if let Some(slot) = mek_core::clock::lock(&self.held).get_mut(&taken.repo).and_then(|s| s.get_mut(usize::from(taken.n))) {
            slot.busy = false;
            if forget {
                slot.machine = None;
            }
        }
        self.freed.notify_waiters();
    }

    /// The held slot whose machine is `machine`, if any: a stop frees it.
    #[must_use]
    pub fn of_machine(&self, machine: &str) -> Option<Taken> {
        let held = mek_core::clock::lock(&self.held);
        for (repo, slots) in held.iter() {
            for (n, slot) in slots.iter().enumerate() {
                if slot.busy && slot.machine.as_deref() == Some(machine) {
                    let gb = self.plans.get(repo).map_or(0, |p| p.gb);
                    return Some(Taken { repo: repo.clone(), n: u8::try_from(n).ok()?, gb, machine: slot.machine.clone() });
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_parse_into_their_own_slots_and_cost_their_owners_box_budget() {
        let boxes = parse_boxes("Auto-Mobile-OSS/simee=100, tinkworks/mek=20").expect("parse");
        assert_eq!(boxes.get("auto-mobile-oss/simee"), Some(&100));
        let plans = box_plans(&boxes);
        assert_eq!(plans.get("box:auto-mobile-oss/simee"), Some(&Plan { count: 1, gb: 100 }));
        assert_eq!(monthly(&plans, "box:auto-mobile-oss"), Cents(1500), "$0.15 a GB of the box's volume");
        assert_eq!(monthly(&plans, "auto-mobile-oss"), Cents(0), "the CI budget pays nothing of it");
        assert!(parse_boxes("simee=100").is_err());
        assert!(parse_boxes("o/r=0").is_err());
    }

    #[test]
    fn plans_parse_and_cost_their_volumes() {
        let plans = parse(" auto-mobile-oss/simee=2:100, tinkworks/mek=1:20 ,").expect("parse");
        assert_eq!(plans.get("auto-mobile-oss/simee"), Some(&Plan { count: 2, gb: 100 }));
        assert_eq!(monthly(&plans, "auto-mobile-oss"), Cents(3_000), "200 GB at 15 cents");
        assert_eq!(monthly(&plans, "tinkworks"), Cents(300));
        assert_eq!(monthly(&plans, "else"), Cents::ZERO);
        for bad in ["simee=2:100", "a/b=2", "a/b=x:1", "a/b=0:10", "a/b=2:0", "a/b=17:10", "a/b=1:501", "a b/c=1:1", "/b=1:1"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert_eq!(parse("").expect("empty"), BTreeMap::new());
    }

    #[test]
    fn a_slots_name_fits_a_fly_volume_name_and_differs_by_repository_and_number() {
        let a = name("auto-mobile-oss/simee", 0);
        assert_eq!(a, name("Auto-Mobile-OSS/simee", 0));
        assert_ne!(a, name("auto-mobile-oss/simee", 1));
        assert_ne!(a, name("tinkworks/mek", 0));
        let v = volume(&name("x/y", 15));
        assert!(v.len() <= 30 && v.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'), "{v}");
    }

    #[test]
    fn a_job_takes_a_free_slot_and_gives_it_back() {
        let slots = Slots::new(parse("o/r=2:10").expect("parse"));
        let first = slots.take("O/R").expect("first");
        let second = slots.take("o/r").expect("second");
        assert_eq!((first.n, second.n, first.gb), (0, 1, 10));
        assert_eq!(slots.take("o/r"), None, "both busy: the job gets a clean machine");
        assert_eq!(slots.take("o/other"), None, "no plan");
        slots.placed(&first, "m1");
        assert_eq!(slots.of_machine("m1").map(|t| t.n), Some(0));
        slots.release(&first, false);
        assert_eq!(slots.of_machine("m1"), None, "a free slot is no one's");
        assert_eq!(slots.take("o/r").and_then(|t| t.machine), Some("m1".to_owned()), "the machine is remembered");
        slots.release(&second, true);
        assert_eq!(slots.take("o/r").map(|t| (t.n, t.machine)), Some((1, None)));
    }

    #[test]
    fn a_job_takes_the_free_slot_that_last_ran_its_kind() {
        let slots = Slots::new(parse("o/r=3:10").expect("parse"));
        let a = slots.take_for("o/r", "lint").expect("a");
        let b = slots.take_for("o/r", "test").expect("b");
        assert_eq!((a.n, b.n), (0, 1));
        slots.release(&a, false);
        slots.release(&b, false);
        assert_eq!(slots.take_for("o/r", "test").map(|t| t.n), Some(1), "the slot warm for tests");
        assert_eq!(slots.take_for("o/r", "check").map(|t| t.n), Some(2), "a fresh one before another kind's");
        assert_eq!(slots.take_for("o/r", "lint").map(|t| t.n), Some(0));
        assert_eq!(slots.take_for("o/r", "lint"), None, "all busy");
    }

    #[test]
    fn patience_is_a_second_over_the_90th_percentile_of_the_last_acquisitions() {
        let slots = Slots::new(parse("o/r=2:10").expect("parse"));
        let cap = Duration::from_secs(90);
        assert_eq!(slots.patience("o/r", cap), cap, "nothing seen yet: the cap");
        for _ in 0..9 {
            slots.acquired("O/R", Duration::ZERO);
        }
        slots.acquired("o/r", Duration::from_secs(30));
        assert_eq!(slots.patience("o/r", cap), Duration::from_secs(1), "9 of 10 at once: the wait is the floor");
        slots.acquired("o/r", Duration::from_secs(12));
        assert_eq!(slots.patience("o/r", cap), Duration::from_secs(13), "the 90th percentile of 11 is the 10th");
        for _ in 0..20 {
            slots.acquired("o/r", Duration::from_secs(200));
        }
        assert_eq!(slots.patience("o/r", cap), cap, "never past what a cold build costs");
        for _ in 0..ACQUIRED_KEPT {
            slots.acquired("o/r", Duration::from_millis(500));
        }
        assert_eq!(slots.patience("o/r", cap), Duration::from_millis(1_500), "only the last ones count");
        assert_eq!(slots.patience("o/other", cap), cap);
    }

    #[tokio::test]
    async fn a_job_that_needs_room_waits_for_a_slot_to_be_freed() {
        let slots = std::sync::Arc::new(Slots::new(parse("o/r=1:10").expect("parse")));
        assert_eq!(slots.take_waiting("o/other").await, None, "no plan: a clean machine at once");
        let held = slots.take_waiting("o/r").await.expect("a free one, at once");
        let waiting = tokio::spawn({
            let slots = slots.clone();
            async move { slots.take_waiting("o/r").await }
        });
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished(), "the only slot is busy");
        slots.release(&held, false);
        assert_eq!(waiting.await.expect("joined").map(|t| t.n), Some(0), "freed, then taken");
    }
}

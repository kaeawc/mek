//! Scoring a fold against the ground truth (PRODUCT.md, "Attention is the budget").
//!
//! A fold turns the raw stream into the few items a person sees. Feed the [`Scorer`] every event
//! (for the truth) and every item the fold showed; it reports precision and recall of "needed you",
//! whether needed items were shown by their deadline, and how many items each decision cost. Two
//! reference folds bracket the range: [`RawFeed`], which shows everything, and [`ByCause`], which
//! shows a cause once, when mek's own rules say it needs the person.

use crate::event::{CauseId, Event, EventKind, InboxKind};
use crate::universe::PersonId;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// What the person saw, from a fold.
pub trait Fold {
    /// Called for every event, in order; calls `show` for each item it puts in front of a person.
    fn observe(&mut self, e: &Event, show: &mut dyn FnMut(PersonId, CauseId, u64));
}

/// The scores of a fold over a stretch of the stream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Score {
    /// Items shown.
    pub shown: u64,
    /// Of those, items whose person and cause needed a decision.
    pub shown_needed: u64,
    /// Distinct (person, cause) pairs that needed a decision.
    pub needed: u64,
    /// Of those, shown at or before the deadline.
    pub caught: u64,
    /// Shown at all, deadline or not.
    pub seen: u64,
    pub precision: f64,
    pub recall: f64,
    /// Items shown per decision needed: 1 is the floor.
    pub shown_per_decision: f64,
}

#[derive(Clone, Copy)]
struct Shown {
    count: u64,
    first_at: u64,
}

/// Ground truth and what a fold showed, per person and cause. It keeps an entry per pair it saw,
/// so score a stretch of the stream rather than an endless one.
#[derive(Default)]
pub struct Scorer {
    needed: BTreeMap<(PersonId, CauseId), u64>,
    shown: BTreeMap<(PersonId, CauseId), Shown>,
}

impl Scorer {
    /// Records an event's ground truth.
    pub fn observe(&mut self, e: &Event) {
        if let (Some(person), Some(need)) = (e.truth.person, e.truth.needed) {
            let deadline = self.needed.entry((person, e.truth.cause)).or_insert(need.deadline_ms);
            *deadline = (*deadline).min(need.deadline_ms);
        }
    }

    /// Records that a fold showed a person an item for a cause.
    pub fn show(&mut self, person: PersonId, cause: CauseId, at_ms: u64) {
        self.shown.entry((person, cause)).and_modify(|s| s.count += 1).or_insert(Shown { count: 1, first_at: at_ms });
    }

    pub fn score(&self) -> Score {
        let shown: u64 = self.shown.values().map(|s| s.count).sum();
        let shown_needed: u64 = self.shown.iter().filter(|(k, _)| self.needed.contains_key(k)).map(|(_, s)| s.count).sum();
        let needed = self.needed.len() as u64;
        let mut caught = 0;
        let mut seen = 0;
        for (k, deadline) in &self.needed {
            if let Some(s) = self.shown.get(k) {
                seen += 1;
                if s.first_at <= *deadline {
                    caught += 1;
                }
            }
        }
        let ratio = |a: u64, b: u64| if b == 0 { 0.0 } else { a as f64 / b as f64 };
        Score {
            shown,
            shown_needed,
            needed,
            caught,
            seen,
            precision: ratio(shown_needed, shown),
            recall: ratio(caught, needed),
            shown_per_decision: ratio(shown, needed),
        }
    }
}

/// Runs a fold over events and scores it.
pub fn score(fold: &mut dyn Fold, events: impl IntoIterator<Item = Event>) -> Score {
    let mut scorer = Scorer::default();
    for e in events {
        scorer.observe(&e);
        let mut shown = Vec::new();
        fold.observe(&e, &mut |p, c, at| shown.push((p, c, at)));
        for (p, c, at) in shown {
            scorer.show(p, c, at);
        }
    }
    scorer.score()
}

/// Shows every event to the person it concerns: raw activity, the default mek refuses.
#[derive(Default)]
pub struct RawFeed;

impl Fold for RawFeed {
    fn observe(&mut self, e: &Event, show: &mut dyn FnMut(PersonId, CauseId, u64)) {
        if let Some(p) = e.truth.person {
            show(p, e.truth.cause, e.at_ms);
        }
    }
}

/// Folds by cause and shows a cause once, when an inbox item for it asks the person to decide.
/// It reads only what mek itself emits, never the ground truth.
#[derive(Default)]
pub struct ByCause {
    shown: BTreeSet<(PersonId, CauseId)>,
}

impl Fold for ByCause {
    fn observe(&mut self, e: &Event, show: &mut dyn FnMut(PersonId, CauseId, u64)) {
        if let EventKind::InboxItem { person, kind: InboxKind::NeedsYou(_), .. } = e.kind
            && self.shown.insert((person, e.truth.cause))
        {
            show(person, e.truth.cause, e.at_ms);
        }
        if let EventKind::CauseResolved { cause, .. } = e.kind {
            self.shown.retain(|(_, c)| *c != cause);
        }
    }
}

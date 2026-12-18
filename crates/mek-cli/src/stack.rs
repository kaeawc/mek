//! Change requests in a stack (docs/platform.md): a change request (CR) is one commit with a stable
//! change id, a branch is a stack of them, and the stack lands bottom-up, one CR at a time.
//!
//! Pure types, no store and no forge: what mek keeps of one branch's stack, and what a push or a
//! landing does to it. A push is the branch as it is now; [`Stack::push`] restacks the CRs mek knows
//! onto it, by change id. Each CR has its patchset, which a new commit or another CR below it makes
//! new: a verdict and a review are of a patchset, so they don't carry over (see [`Why`]). The CR
//! below one that lands keeps its patchset.

use std::collections::{HashMap, HashSet};
use std::fmt;

use serde::{Deserialize, Serialize};

/// The id a change keeps across amends, rebases and reorders: a `Change-Id` trailer or jj's change
/// id. 1 to 64 ASCII letters and digits.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ChangeId(String);

impl TryFrom<String> for ChangeId {
    type Error = String;

    fn try_from(id: String) -> Result<ChangeId, String> {
        ChangeId::new(&id).ok_or_else(|| "not a change id".to_owned())
    }
}

impl From<ChangeId> for String {
    fn from(id: ChangeId) -> String {
        id.0
    }
}

impl ChangeId {
    pub const MAX: usize = 64;

    pub fn new(id: &str) -> Option<ChangeId> {
        let fits = (1..=Self::MAX).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric());
        fits.then(|| ChangeId(id.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ChangeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A commit's full id: 40 (SHA-1) or 64 (SHA-256) lowercase hex digits.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CommitId(String);

impl TryFrom<String> for CommitId {
    type Error = String;

    fn try_from(id: String) -> Result<CommitId, String> {
        CommitId::new(&id).ok_or_else(|| "not a commit id".to_owned())
    }
}

impl From<CommitId> for String {
    fn from(id: CommitId) -> String {
        id.0
    }
}

impl CommitId {
    pub fn new(id: &str) -> Option<CommitId> {
        let fits = matches!(id.len(), 40 | 64) && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        fits.then(|| CommitId(id.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CommitId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a CR's commit sits on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Below {
    /// The branch the stack lands on.
    Base,
    /// Another open CR of the stack.
    Change(ChangeId),
}

/// One change request: its change id and its newest patchset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cr {
    pub change: ChangeId,
    pub commit: CommitId,
    /// From 1, one more each time the commit or what is below it changes.
    pub patchset: u32,
    /// What this patchset sits on.
    pub below: Below,
}

/// Where a change id is in its stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Open,
    Landed,
    Dropped,
}

/// Why a CR has the patchset it has after a push.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// A change id mek hadn't seen: patchset 1.
    New,
    /// The same commit on the same CR: the patchset, its verdict and its reviews stay.
    Unchanged,
    /// Its own commit is another, and nothing below it changed: a new patchset.
    Amended,
    /// Another CR is below it, or the one below has a new patchset: a new patchset. It may have been
    /// edited as well; without the trees mek can't tell, so reviews don't carry over.
    Restacked,
    /// Dropped before and pushed again: a new patchset unless commit and CR below are the same.
    Reopened,
}

/// What a push did: each open CR bottom first, and the change ids it dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restack {
    pub open: Vec<(ChangeId, Why)>,
    pub dropped: Vec<ChangeId>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StackError {
    #[error("change {0} is in the push twice: each commit needs its own change id")]
    Twice(ChangeId),
    #[error("change {0} has landed: a commit that changes it needs a new change id")]
    LandedChanged(ChangeId),
    #[error("change {landed} has landed but is above {open}, which hasn't")]
    LandedAbove { landed: ChangeId, open: ChangeId },
    #[error("change {0} isn't open in this stack")]
    NotOpen(ChangeId),
    #[error("change {change} sits on {below}, which hasn't landed: a stack lands bottom-up")]
    NotBottom { change: ChangeId, below: ChangeId },
    #[error("change {0} has had as many patchsets as mek counts")]
    TooManyPatchsets(ChangeId),
    #[error("a push has {got} commits; mek takes {max} at most")]
    TooManyCommits { got: usize, max: usize },
    #[error("a stack of version {0} isn't one mek reads")]
    Version(u32),
    #[error("a stored stack is inconsistent: {0}")]
    Inconsistent(&'static str),
}

/// The most commits one push may hold, as many as GitHub lists for a pull request; a longer one is
/// refused and changes nothing.
pub const MAX_STACK: usize = 250;

/// The most landed and the most dropped CRs a stack remembers, each: the newest are kept, the oldest
/// forgotten. A forgotten change id is new again if it is pushed, even with its landed commit at the
/// bottom of an unrebased branch. That's harmless in these pure types (the landing would be empty);
/// a store that lands changes must keep landed ids without a limit or check a pushed commit against
/// main's history.
pub const MAX_HISTORY: usize = 1000;

/// A stack as it is stored: [`Stack::from_parts`] takes it back and re-checks it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackParts {
    pub version: u32,
    pub open: Vec<Cr>,
    pub landed: Vec<Cr>,
    pub dropped: Vec<Cr>,
}

/// One branch's CRs. Each change id is in exactly one of the three lists.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "StackParts", into = "StackParts")]
pub struct Stack {
    /// Bottom first: each sits on the one before it, the first on the base.
    open: Vec<Cr>,
    /// In the order they landed.
    landed: Vec<Cr>,
    /// Their last patchset.
    dropped: Vec<Cr>,
}

impl TryFrom<StackParts> for Stack {
    type Error = StackError;

    fn try_from(parts: StackParts) -> Result<Stack, StackError> {
        Stack::from_parts(parts)
    }
}

impl From<Stack> for StackParts {
    fn from(stack: Stack) -> StackParts {
        stack.into_parts()
    }
}

impl Stack {
    /// What [`StackParts::version`] says of a stack written now.
    pub const VERSION: u32 = 1;

    pub fn new() -> Stack {
        Stack::default()
    }

    pub fn into_parts(self) -> StackParts {
        StackParts { version: Self::VERSION, open: self.open, landed: self.landed, dropped: self.dropped }
    }

    /// A stack back from what was stored, refused unless every invariant holds: a known version,
    /// bounded lists, patchsets from 1, each change id in one list once, and the open CRs each on the
    /// one before, the first on the base.
    pub fn from_parts(parts: StackParts) -> Result<Stack, StackError> {
        let StackParts { version, open, landed, dropped } = parts;
        if version != Self::VERSION {
            return Err(StackError::Version(version));
        }
        if open.len() > MAX_STACK || landed.len() > MAX_HISTORY || dropped.len() > MAX_HISTORY {
            return Err(StackError::Inconsistent("a list is longer than mek keeps"));
        }
        let mut seen = HashSet::new();
        for cr in open.iter().chain(&landed).chain(&dropped) {
            if cr.patchset == 0 {
                return Err(StackError::Inconsistent("a patchset is 0"));
            }
            if !seen.insert(&cr.change) {
                return Err(StackError::Inconsistent("a change id is in the stack twice"));
            }
            if cr.below == Below::Change(cr.change.clone()) {
                return Err(StackError::Inconsistent("a change sits on itself"));
            }
        }
        let mut under = Below::Base;
        for cr in &open {
            if cr.below != under {
                return Err(StackError::Inconsistent("an open change isn't on the one before it"));
            }
            under = Below::Change(cr.change.clone());
        }
        if landed.iter().any(|cr| cr.below != Below::Base) {
            return Err(StackError::Inconsistent("a landed change isn't on the base"));
        }
        let landed_ids: HashSet<&ChangeId> = landed.iter().map(|cr| &cr.change).collect();
        if dropped.iter().any(|cr| matches!(&cr.below, Below::Change(c) if landed_ids.contains(c))) {
            return Err(StackError::Inconsistent("a dropped change sits on a landed one"));
        }
        Ok(Stack { open, landed, dropped })
    }

    /// Bottom first.
    pub fn open(&self) -> &[Cr] {
        &self.open
    }

    /// In the order they landed.
    pub fn landed(&self) -> &[Cr] {
        &self.landed
    }

    pub fn dropped(&self) -> &[Cr] {
        &self.dropped
    }

    pub fn find(&self, change: &ChangeId) -> Option<(&Cr, State)> {
        let lists = [(&self.open, State::Open), (&self.landed, State::Landed), (&self.dropped, State::Dropped)];
        lists.into_iter().find_map(|(list, state)| list.iter().find(|cr| cr.change == *change).map(|cr| (cr, state)))
    }

    /// The CR that lands next, once it is ready: the bottom one.
    pub fn next_to_land(&self) -> Option<&Cr> {
        self.open.first()
    }

    /// Restacks onto the branch as pushed: `commits` bottom first, each with its change id. CRs that
    /// landed may still be at the bottom of the branch, with the commit they landed with; they are
    /// passed over. An open CR missing from the push is dropped (an empty push, or a deleted branch,
    /// drops them all); a dropped one in it opens again. On an error the stack is as it was.
    ///
    /// `commits` must be the branch's first-parent chain, bottom up: each commit's parent is the one
    /// before it. mek can't check parents here, so a commit id has to imply its parent, as it does in
    /// git (a new parent is a new commit). A list that isn't a chain reads as `Unchanged` for a CR
    /// whose commit is the same. Rebasing the whole stack onto a newer main gives every commit a new
    /// id, so the bottom CR reads as `Amended`, not as moved: its patchset is new all the same.
    ///
    /// More than [`MAX_STACK`] commits are refused. Costs a pass over the push and the stack's lists
    /// with hashed lookups, each bounded by [`MAX_STACK`] and [`MAX_HISTORY`].
    pub fn push(&mut self, commits: &[(ChangeId, CommitId)]) -> Result<Restack, StackError> {
        if commits.len() > MAX_STACK {
            return Err(StackError::TooManyCommits { got: commits.len(), max: MAX_STACK });
        }
        let known: HashMap<&ChangeId, (&Cr, State)> = self
            .open
            .iter()
            .map(|cr| (cr, State::Open))
            .chain(self.landed.iter().map(|cr| (cr, State::Landed)))
            .chain(self.dropped.iter().map(|cr| (cr, State::Dropped)))
            .map(|(cr, state)| (&cr.change, (cr, state)))
            .collect();

        let mut seen: HashSet<&ChangeId> = HashSet::with_capacity(commits.len());
        let mut first_open: Option<&ChangeId> = None;
        for (change, commit) in commits {
            if !seen.insert(change) {
                return Err(StackError::Twice(change.clone()));
            }
            match known.get(change) {
                Some((cr, State::Landed)) if cr.commit != *commit => return Err(StackError::LandedChanged(change.clone())),
                Some((_, State::Landed)) => {
                    if let Some(open) = first_open {
                        return Err(StackError::LandedAbove { landed: change.clone(), open: open.clone() });
                    }
                }
                _ => first_open = first_open.or(Some(change)),
            }
        }

        let mut open: Vec<Cr> = Vec::with_capacity(commits.len());
        let mut whys = Vec::with_capacity(commits.len());
        // Whether the CR just below has a new patchset, which moves every one above it.
        let mut moved = false;
        for (change, commit) in commits {
            let entry = known.get(change);
            if matches!(entry, Some((_, State::Landed))) {
                continue;
            }
            let below = open.last().map_or(Below::Base, |cr| Below::Change(cr.change.clone()));
            let (patchset, why) = match entry {
                None => (1, Why::New),
                Some((old, state)) => {
                    let same = old.commit == *commit && old.below == below;
                    let why = match state {
                        State::Dropped => Why::Reopened,
                        _ if same => Why::Unchanged,
                        _ if old.below != below || moved => Why::Restacked,
                        _ => Why::Amended,
                    };
                    let patchset = if same {
                        old.patchset
                    } else {
                        old.patchset.checked_add(1).ok_or_else(|| StackError::TooManyPatchsets(change.clone()))?
                    };
                    (patchset, why)
                }
            };
            moved = entry.map(|(old, _)| old.patchset) != Some(patchset);
            open.push(Cr { change: change.clone(), commit: commit.clone(), patchset, below });
            whys.push((change.clone(), why));
        }

        let in_push: HashSet<&ChangeId> = open.iter().map(|cr| &cr.change).collect();
        let gone: Vec<Cr> = self.open.iter().filter(|cr| !in_push.contains(&cr.change)).cloned().collect();
        let mut dropped_now = Vec::with_capacity(gone.len());
        dropped_now.extend(gone.iter().map(|cr| cr.change.clone()));
        let mut still: Vec<Cr> = self.dropped.iter().filter(|cr| !in_push.contains(&cr.change)).cloned().collect();
        still.extend(gone);
        drop(known);
        self.dropped = still;
        keep_newest(&mut self.dropped);
        self.open = open;
        Ok(Restack { open: whys, dropped: dropped_now })
    }

    /// Lands `change`, which must be the bottom open CR. The one above it then sits on the base, with
    /// the same patchset: what it was reviewed on is what landed.
    pub fn land(&mut self, change: &ChangeId) -> Result<(), StackError> {
        let Some(at) = self.open.iter().position(|cr| cr.change == *change) else {
            return Err(StackError::NotOpen(change.clone()));
        };
        if let Some(below) = at.checked_sub(1).and_then(|i| self.open.get(i)) {
            return Err(StackError::NotBottom { change: change.clone(), below: below.change.clone() });
        }
        let landed = self.open.remove(at);
        if let Some(next) = self.open.first_mut() {
            next.below = Below::Base;
        }
        // A dropped CR that sat on this one sits on the base now, as the open one above did.
        for cr in self.dropped.iter_mut().filter(|cr| cr.below == Below::Change(landed.change.clone())) {
            cr.below = Below::Base;
        }
        self.landed.push(landed);
        keep_newest(&mut self.landed);
        Ok(())
    }
}

/// Forgets the oldest CRs of a history list past [`MAX_HISTORY`].
fn keep_newest(list: &mut Vec<Cr>) {
    let excess = list.len().saturating_sub(MAX_HISTORY);
    list.drain(..excess);
}

#[cfg(test)]
mod tests;

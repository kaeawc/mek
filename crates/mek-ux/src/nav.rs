//! What the one tab list shows: a short list of pinned surfaces, then everything else behind one
//! "More" (owner, 2026-12-18: what belongs on top depends on the person; a solo developer wants
//! their open changes and their milestones, a team or an enterprise more tools at hand, and none
//! of it set in stone). A [`Preset`] is a starting list for a persona; a person pins, unpins and
//! reorders from there, and their list is kept in their session.
//!
//! A pin names a surface, not a route: it opens at the scope the person is at when that scope has
//! the surface as a tab, else at the nearest broader scope that does. So "Changes" under one
//! repository is that repository's changes, and at your scope it is all of yours, and the list
//! never shows the same surface twice.

use crate::{Scope, TABS, Tab, tabs};

/// A starting list for a persona.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preset {
    /// Its name in a session: lowercase letters.
    pub id: &'static str,
    pub title: &'static str,
    /// Whom it suits, in a few words.
    pub who: &'static str,
    /// The surfaces pinned, in order, by chunk. `None`: every tab of the scope, then yours.
    pub pins: Option<&'static [&'static str]>,
}

/// The presets, in the order the app offers them. The first is a new person's.
pub static PRESETS: &[Preset] = &[
    Preset { id: "solo", title: "Solo", who: "One person and their agents", pins: Some(&["changes", "milestones", "inbox"]) },
    Preset {
        id: "team",
        title: "Team",
        who: "Reviewing others' work",
        pins: Some(&["inbox", "changes", "queue", "milestones", "issues", "security", "insights"]),
    },
    Preset {
        id: "admin",
        title: "Admin",
        who: "Access, money and policy",
        pins: Some(&["inbox", "people", "security", "billing", "insights", "settings"]),
    },
    Preset { id: "all", title: "Everything", who: "Every tab, nothing folded", pins: None },
];

/// The most surfaces a person pins.
pub const MAX_PINS: usize = 12;

/// A person's tab list: a preset as it ships, or their own pins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pins {
    Preset(&'static Preset),
    Own(Vec<&'static str>),
}

impl Default for Pins {
    fn default() -> Self {
        Pins::Preset(&PRESETS[0])
    }
}

impl Pins {
    /// The preset `id`, if it is one.
    pub fn preset(id: &str) -> Option<Pins> {
        PRESETS.iter().find(|p| p.id == id).map(Pins::Preset)
    }

    /// A person's own list: each a surface [`pinnable`] names, each once, at most [`MAX_PINS`].
    /// `None` when any isn't.
    pub fn own<'a>(chunks: impl IntoIterator<Item = &'a str>) -> Option<Pins> {
        let mut out: Vec<&'static str> = Vec::new();
        for c in chunks {
            let known = pinnable().find(|p| *p == c)?;
            if out.contains(&known) || out.len() >= MAX_PINS {
                return None;
            }
            out.push(known);
        }
        Some(Pins::Own(out))
    }

    /// The surfaces pinned, in order. `None`: every tab.
    pub fn list(&self) -> Option<&[&'static str]> {
        match self {
            Pins::Preset(p) => p.pins,
            Pins::Own(v) => Some(v),
        }
    }

    /// The preset it is, if the person hasn't changed it.
    pub fn preset_id(&self) -> Option<&'static str> {
        match self {
            Pins::Preset(p) => Some(p.id),
            Pins::Own(_) => None,
        }
    }

    /// The list as the person's own, to change: a preset's pins, or for "every tab", every
    /// surface that can be pinned.
    pub fn to_own(&self) -> Vec<&'static str> {
        match self.list() {
            Some(v) => v.to_vec(),
            None => pinnable().take(MAX_PINS).collect(),
        }
    }

    pub fn is_pinned(&self, chunk: &str) -> bool {
        self.list().is_none_or(|v| v.contains(&chunk))
    }

    /// Pins `chunk` last. Nothing when it is pinned already, can't be, or the list is full.
    pub fn pin(&mut self, chunk: &str) {
        let mut v = self.to_own();
        if let Some(c) = pinnable().find(|p| *p == chunk)
            && !v.contains(&c)
            && v.len() < MAX_PINS
        {
            v.push(c);
            *self = Pins::Own(v);
        }
    }

    pub fn unpin(&mut self, chunk: &str) {
        let mut v = self.to_own();
        v.retain(|c| *c != chunk);
        *self = Pins::Own(v);
    }

    /// Moves `chunk` one place up the list.
    pub fn raise(&mut self, chunk: &str) {
        let mut v = self.to_own();
        if let Some(i) = v.iter().position(|c| *c == chunk)
            && i > 0
        {
            v.swap(i, i - 1);
        }
        *self = Pins::Own(v);
    }
}

/// Every surface a person can pin, in [`TABS`] order, once each: a tab at your scope, an
/// organization's, a directory's or a repository's. Not a change's own tabs, which belong to one
/// change, nor an overview, which is the breadcrumb's.
pub fn pinnable() -> impl Iterator<Item = &'static str> {
    TABS.iter()
        .enumerate()
        .filter(|(_, t)| t.scope != Scope::Change && t.title != "Overview")
        .filter(|(i, t)| !TABS[..*i].iter().any(|u| u.chunk == t.chunk))
        .map(|(_, t)| t.chunk)
}

/// What `chunk` is called in the list: its tab's title.
pub fn title(chunk: &str) -> &'static str {
    TABS.iter().find(|t| t.chunk == chunk).map_or("", |t| t.title)
}

/// The tab a pin opens at `level`: the scope's own, else the nearest broader scope's, else (for
/// a surface only an organization or a repository has, such as billing at your scope) its first
/// tab outside a change.
pub fn resolve(chunk: &str, level: Scope) -> Option<&'static Tab> {
    [Scope::Change, Scope::Repo, Scope::Dir, Scope::Org, Scope::You]
        .into_iter()
        .filter(|s| *s <= level)
        .find_map(|s| TABS.iter().find(|t| t.scope == s && t.chunk == chunk))
        .or_else(|| TABS.iter().find(|t| t.scope != Scope::Change && t.chunk == chunk))
}

/// The tab list at `level`: what shows, and what waits behind "More".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arranged {
    pub shown: Vec<&'static Tab>,
    pub more: Vec<&'static Tab>,
}

/// Arranges the tab list at `level` for `pins`. With every tab, the scope's tabs then yours, as
/// before pins. Otherwise a change's own tabs (its overview, review, checks and files) lead, as
/// they are one change's views; then the pins, each once; then the scope's other tabs and yours
/// that no pin shows, behind More.
pub fn arrange(level: Scope, pins: &Pins) -> Arranged {
    let Some(list) = pins.list() else {
        let mut shown: Vec<&'static Tab> = Vec::new();
        if level != Scope::You {
            shown.extend(tabs(level));
        }
        shown.extend(tabs(Scope::You));
        return Arranged { shown, more: Vec::new() };
    };
    let mut shown: Vec<&'static Tab> = Vec::new();
    if level == Scope::Change {
        shown.extend(tabs(Scope::Change));
    }
    for c in list {
        if let Some(t) = resolve(c, level)
            && !shown.iter().any(|s| s.chunk == t.chunk)
        {
            shown.push(t);
        }
    }
    let mut more: Vec<&'static Tab> = Vec::new();
    let rest = if level == Scope::You { tabs(Scope::You).collect::<Vec<_>>() } else { tabs(level).chain(tabs(Scope::You)).collect() };
    for t in rest {
        if !shown.iter().chain(&more).any(|s| s.chunk == t.chunk) {
            more.push(t);
        }
    }
    Arranged { shown, more }
}

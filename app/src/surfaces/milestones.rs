//! Milestones: how far along each is, the least done first (owner, 2026-12-18: a solo developer
//! wants every issue's progress on its milestone in one view). Each row's bar is its issues closed,
//! ready, claimed by someone and blocked; choosing one lists its open issues, what moves next first.

use rune::{Cx, El, col, el, row};

use crate::State;
use crate::fold::{self, Class};
use crate::surfaces::Surface;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "milestones", render }
}

/// A milestone of the sample tenant: its repository and title, then its issues by state.
pub struct Milestone {
    pub repo: &'static str,
    pub title: &'static str,
    pub closed: u32,
    pub ready: u32,
    pub claimed: u32,
    pub blocked: u32,
    pub due: &'static str,
}

impl Milestone {
    pub const fn open(&self) -> u32 {
        self.ready + self.claimed + self.blocked
    }

    pub const fn total(&self) -> u32 {
        self.closed + self.open()
    }

    /// The share closed, from 0 to 1.
    pub fn done(&self) -> f32 {
        if self.total() == 0 { 1.0 } else { self.closed as f32 / self.total() as f32 }
    }
}

const fn m(repo: &'static str, title: &'static str, closed: u32, ready: u32, claimed: u32, blocked: u32, due: &'static str) -> Milestone {
    Milestone { repo, title, closed, ready, claimed, blocked, due }
}

/// Fictional sample data, as every surface's, sorted least done first.
pub const MILESTONES: &[Milestone] = &[
    m("ledger", "Multi-currency invoices", 3, 7, 2, 2, "Jan 30"),
    m("gateway", "Per-tenant rate limits", 6, 3, 2, 1, "Jan 16"),
    m("site", "Pricing page refresh", 5, 2, 1, 0, "Jan 9"),
    m("ledger", "Close periods atomically", 11, 2, 2, 1, "Dec 23"),
    m("gateway", "Cursor pagination", 9, 1, 1, 0, "Dec 20"),
    m("ledger", "Refunds and proration", 17, 0, 1, 0, "Dec 19"),
];

/// A milestone's open issues, the sample's: blocked and claimed first, as what moves next.
const ISSUES: &[(&str, &str)] = &[
    ("#118 Convert at the rate of the invoice date", "Claimed · waaagh-impl, lapses in 2h"),
    ("#121 Round per line in the invoice's currency", "Blocked by gateway#88"),
    ("#124 Show both amounts on the PDF", "Ready"),
    ("#126 Store the rate each invoice used", "Ready"),
];

/// The bar: closed, ready, claimed and blocked, each its share of the width, in flat colors.
fn bar(key: String, it: &Milestone, p: &Pal) -> El {
    let label =
        format!("{:.0}% done: {} closed, {} ready, {} claimed, {} blocked", it.done() * 100.0, it.closed, it.ready, it.claimed, it.blocked);
    let mut r = row().key(key).role("img").label(label.clone()).help(label).w_full().h(6.0).radius(3.0).fill(p.line);
    for (n, c) in [(it.closed, p.ok), (it.ready, p.accent.alpha(0.35)), (it.claimed, p.accent), (it.blocked, p.warn)] {
        if n > 0 {
            r = r.child(el().h(6.0).fill(c).grow(n as f32));
        }
    }
    r
}

fn row_view(i: usize, selected: bool, p: Pal) -> El {
    let it = &MILESTONES[i];
    let inner = ui::cells(&[
        (0.0, col().gap(2.0).child(t(it.title, ui::body(), p.ink)).child(t(format!("{} · due {}", it.repo, it.due), ui::small(), p.muted))),
        (160.0, bar(format!("milestone-bar-{i}"), it, &p)),
        (64.0, t(format!("{} / {}", it.closed, it.total()), ui::small(), p.muted)),
    ]);
    ui::select_row(format!("milestone-{i}"), i, selected, &p, inner.h(ui::row_h(44.0)))
}

fn detail(i: usize, p: &Pal) -> El {
    let it = &MILESTONES[i];
    let mut c = col().key("milestone-detail").w_full().gap(ui::sp::X3).child(t(it.title, ui::strong(), p.ink)).child(t(
        format!("{} of {} closed · {} open · due {}", it.closed, it.total(), it.open(), it.due),
        ui::small(),
        p.muted,
    ));
    for (n, (title, state)) in ISSUES.iter().enumerate().take(it.open() as usize) {
        c = c.child(col().key(format!("milestone-issue-{n}")).w_full().gap(2.0).child(t(*title, ui::body(), p.ink)).child(t(
            *state,
            ui::small(),
            if state.starts_with("Blocked") { p.warn } else { p.muted },
        )));
    }
    c
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let sel = s.selected().min(MILESTONES.len() - 1);
    // What needs you leads: a milestone with blocked work, then the least done. One with nothing
    // blocked and most of it closed folds as on track.
    let f = fold::fold(MILESTONES.len(), usize::MAX, |i| {
        let it = &MILESTONES[i];
        if it.blocked > 0 {
            Class::Decide(u32::try_from(i).unwrap_or(u32::MAX))
        } else if it.done() < 0.5 {
            Class::Decide(u32::try_from(i + MILESTONES.len()).unwrap_or(u32::MAX))
        } else {
            Class::Fold { group: "on track", why: "Nothing blocked and most of it closed." }
        }
    })
    .fit(ui::rows_here());
    let list = ui::folded_list(s, "milestone-list", &f, 44.0, row_view, &p);
    let open: u32 = MILESTONES.iter().map(Milestone::open).sum();
    let context = format!("{} open, {open} open issues", MILESTONES.len());
    col().key("milestones").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Milestones", &context, "milestones", &p)).child(ui::ask(
        s,
        "milestones",
        None,
        || ui::split(s, "milestones-body", list, detail(sel, &p), 360.0, 480.0, false, &p),
        &p,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn least_done_first() {
        let done: Vec<f32> = MILESTONES.iter().map(Milestone::done).collect();
        assert!(done.windows(2).all(|w| w[0] <= w[1]), "{done:?}");
    }
}

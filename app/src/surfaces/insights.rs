//! Insights: trends for an organization or a repository, each a sparkline; selecting one shows
//! its numbers beside it.

use mek_ux::Scope;
use rune::{Cx, El, col, row};

use crate::State;
use crate::surfaces::Surface;
use crate::ui::{self, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "insights", render }
}

/// Trend, unit, what it means, good when it goes up.
const TRENDS: &[(&str, &str, &str, bool)] = &[
    ("Main's health", "pass rate", "Runs of main that passed, per day.", true),
    ("Time to merge", "hours", "From a change's first push to its merge, the median per day.", false),
    ("Cost", "dollars", "Machine time per day, at cost × 1.3.", false),
    ("Flake rate", "share of runs", "Runs that failed and then passed with no change.", false),
];

fn values(s: &State, name: &str) -> Vec<f32> {
    let live = &s.feed.series;
    match name {
        "Main's health" if live.health.len() >= 2 => live.health.clone(),
        "Cost" if live.spend.len() >= 2 => live.spend.clone(),
        _ => ui::sample_trend(&format!("{}{name}", s.repo()), 24),
    }
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let items: Vec<El> = TRENDS
        .iter()
        .map(|(name, _, _, up)| {
            let v = values(s, name);
            let rising = v.last() >= v.first();
            let c = if rising == *up { p.ok } else { p.warn };
            row().w_full().gap(ui::sp::X3).center_y().child(t(*name, ui::body(), p.ink).grow(1.0).shrink()).child(ui::sparkline(&v, c))
        })
        .collect();
    let sel = s.selected().min(TRENDS.len() - 1);
    let (name, unit, what, _) = TRENDS[sel];
    let v = values(s, name);
    let last = v.last().copied().unwrap_or(0.0);
    let side = col()
        .key("insight-detail")
        .w_full()
        .gap(ui::sp::X3)
        .child(t(name, ui::strong(), p.ink))
        .child(ui::sparkline(&v, p.accent).help(format!("{name}, last {} days", v.len())))
        .child(ui::kv("Now", format!("{} {unit}", ui::num(last)), &p))
        .child(ui::para(what, p.muted));
    let rows = ui::rows(s, "insight-list", "fold-insights", items, "Other trends.", &p);
    let at = if s.level() == Scope::Repo { s.repo().to_string() } else { s.org.name.to_string() };
    col().key("insights").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Insights", &at, "insights", &p)).child(ui::ask_q(
        s,
        "insights",
        Some(crate::choices::statement("Main is steadier than last week.", false)),
        None,
        || ui::split(s, "insights-body", rows, side, 380.0, 480.0, false, &p),
        &p,
    ))
}

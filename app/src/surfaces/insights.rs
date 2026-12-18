//! Insights: what changed since last week and why. Each trend is a sentence of how it moved, with
//! its cause where mek knows it; worse ones first, then better, and those that didn't move last
//! (`mek_ux::insight`). Selecting one shows its week beside it.

use mek_ux::Scope;
use mek_ux::insight::{Moved, Trend, Unit};
use rune::{Cx, El, col, row};

use crate::State;
use crate::surfaces::Surface;
use crate::ui::{self, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "insights", render }
}

/// A trend from the sample data: the trend, why it moved, what it measures, and its last seven days.
struct Sample {
    trend: Trend,
    cause: &'static str,
    what: &'static str,
    days: &'static [f32],
}

const SAMPLES: &[Sample] = &[
    Sample {
        trend: Trend { name: "Flaky runs", unit: Unit::Count, before: 6.0, now: 1.0, up_is_good: false },
        cause: "Five of last week's six were gateway's e2e suite racing its database; it now waits for it.",
        what: "Runs that failed and then passed with no change, this week.",
        days: &[2.0, 1.0, 1.0, 0.0, 1.0, 0.0, 0.0],
    },
    Sample {
        trend: Trend { name: "Time to merge", unit: Unit::Hours, before: 2.4, now: 3.1, up_is_good: false },
        cause: "Changes in payments/ wait for a second reviewer: it asks for 2 people.",
        what: "From a change's first push to its merge, the median this week.",
        days: &[2.4, 2.6, 2.9, 3.0, 3.3, 3.2, 3.1],
    },
    Sample {
        trend: Trend { name: "Jobs answered by reuse", unit: Unit::Percent, before: 52.0, now: 61.0, up_is_good: true },
        cause: "An earlier passing run with the same inputs answers the job instead of a machine.",
        what: "The share of jobs answered from an earlier result, this week.",
        days: &[52.0, 55.0, 57.0, 60.0, 59.0, 61.0, 61.0],
    },
    Sample {
        trend: Trend { name: "Main's pass rate", unit: Unit::Percent, before: 96.0, now: 95.0, up_is_good: true },
        cause: "",
        what: "Runs of main that passed, this week.",
        days: &[96.0, 97.0, 95.0, 96.0, 94.0, 95.0, 95.0],
    },
    Sample {
        trend: Trend { name: "Cost a day", unit: Unit::Dollars, before: 0.62, now: 0.64, up_is_good: false },
        cause: "",
        what: "Machine time a day, at cost × 1.3, the mean this week.",
        days: &[0.60, 0.66, 0.62, 0.65, 0.63, 0.66, 0.64],
    },
];

/// A trend's week, from the sample data. The live feed's series are not used here: its health is a
/// share of 1 and its spend adds up over the month, so neither is a week of this trend's values.
fn week(x: &Sample) -> (Trend, Vec<f32>) {
    (x.trend, x.days.to_vec())
}

/// The trends in the page's order: worse, then better, then the ones that held.
fn ordered() -> Vec<(&'static Sample, Trend, Vec<f32>)> {
    let mut v: Vec<_> = SAMPLES
        .iter()
        .map(|x| {
            let (trend, days) = week(x);
            (x, trend, days)
        })
        .collect();
    v.sort_by_key(|(_, trend, _)| trend.moved());
    v
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let all = ordered();
    let items: Vec<El> = all
        .iter()
        .map(|(x, trend, days)| {
            let moved = trend.moved();
            let tone = match moved {
                Moved::Better => p.ok,
                Moved::Worse => p.warn,
                Moved::Same => p.muted,
            };
            let why = if moved == Moved::Same || x.cause.is_empty() { "No change worth a line." } else { x.cause };
            // A phone shows the sentence; the cause is a step away, in the detail.
            let mut words = col().grow(1.0).shrink().gap(2.0).child(t(trend.sentence(), ui::body(), p.ink));
            if !ui::phone() {
                words = words.child(t(why, ui::small(), p.muted).wrap());
            }
            row().w_full().gap(ui::sp::X3).center_y().child(words).child(ui::sparkline(days, tone).help(format!(
                "{}, the last {} days",
                trend.name,
                days.len()
            )))
        })
        .collect();
    let sel = s.selected().min(all.len() - 1);
    let (x, trend, days) = &all[sel];
    let side = col()
        .key("insight-detail")
        .w_full()
        .gap(ui::sp::X3)
        .child(t(trend.name, ui::strong(), p.ink))
        .child(ui::sparkline(days, p.accent).help(format!("{}, the last {} days", trend.name, days.len())))
        .child(ui::kv("This week", trend.unit.write(trend.now), &p))
        .child(ui::kv("Last week", trend.unit.write(trend.before), &p))
        .child(ui::para(if x.cause.is_empty() || trend.moved() == Moved::Same { x.what } else { x.cause }, p.ink))
        .child(ui::para(x.what, p.muted));
    let rows = ui::rows(s, "insight-list", "fold-insights", items, "Trends that held.", &p);
    let at = if s.level() == Scope::Repo { s.repo().to_string() } else { s.org.name.to_string() };
    let moved: Vec<&Trend> = all.iter().map(|(_, trend, _)| trend).filter(|trend| trend.moved() != Moved::Same).collect();
    let line = match moved.as_slice() {
        [] => "Nothing moved since last week.".to_string(),
        [one] => one.sentence(),
        [first, rest @ ..] => format!("{} {} more moved.", first.sentence(), rest.len()),
    };
    let worse = moved.first().is_some_and(|trend| trend.moved() == Moved::Worse);
    col().key("insights").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Insights", &at, "insights", &p)).child(ui::ask_q(
        s,
        "insights",
        Some(if worse { crate::choices::waiting(&line) } else { crate::choices::statement(&line, false) }),
        None,
        || ui::split(s, "insights-body", rows, side, 380.0, 480.0, false, &p),
        &p,
    ))
}

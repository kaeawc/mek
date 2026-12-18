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
    /// The repositories the cause is about; at another repository's scope it isn't shown.
    about: &'static [&'static str],
    what: &'static str,
    days: &'static [f32],
}

/// The same week as Checks' trends (queue.rs): 6 flaky failures, 71% reused, main's run 1m 48s.
const SAMPLES: &[Sample] = &[
    Sample {
        trend: Trend { name: "Main's pass rate", unit: Unit::Percent, before: 98.0, now: 84.0, up_is_good: true },
        cause: "#409 broke ledger's main today; Checks shows the bisect and who is on it.",
        about: &["ledger"],
        what: "Runs of main that passed, this week.",
        days: &[100.0, 100.0, 97.0, 100.0, 100.0, 88.0, 40.0],
    },
    Sample {
        trend: Trend { name: "Time to merge", unit: Unit::Hours, before: 2.4, now: 3.1, up_is_good: false },
        cause: "Changes in payments/ wait for a second reviewer: it asks for 2 people.",
        about: &["ledger", "gateway"],
        what: "From a change's first push to its merge, the median this week.",
        days: &[2.4, 2.6, 2.9, 3.0, 3.3, 3.2, 3.1],
    },
    Sample {
        trend: Trend { name: "Flaky failures", unit: Unit::Count, before: 14.0, now: 6.0, up_is_good: false },
        cause: "Three tests still flake; Checks names them and their owners.",
        about: &[],
        what: "Runs that failed and then passed with no change, this week.",
        days: &[3.0, 2.0, 3.0, 1.0, 2.0, 1.0, 1.0],
    },
    Sample {
        trend: Trend { name: "Jobs answered by reuse", unit: Unit::Percent, before: 63.0, now: 71.0, up_is_good: true },
        cause: "An earlier passing run with the same inputs answers the job instead of a machine.",
        about: &[],
        what: "The share of jobs answered from an earlier result, this week.",
        days: &[63.0, 65.0, 66.0, 68.0, 70.0, 70.0, 71.0],
    },
    Sample {
        trend: Trend { name: "Main's median run", unit: Unit::Seconds, before: 151.0, now: 108.0, up_is_good: false },
        cause: "Reuse answers more of main's jobs, so fewer need a machine.",
        about: &[],
        what: "How long a run of main takes, the median this week.",
        days: &[151.0, 140.0, 131.0, 122.0, 115.0, 110.0, 108.0],
    },
    Sample {
        trend: Trend { name: "Cost a day", unit: Unit::Dollars, before: 0.49, now: 0.51, up_is_good: false },
        cause: "",
        about: &[],
        what: "Machine time a day, at cost × 1.3, the mean this week.",
        days: &[0.47, 0.53, 0.50, 0.52, 0.49, 0.53, 0.51],
    },
];

/// The trends in the page's order: worse, then better, then the ones that held.
fn ordered() -> Vec<(&'static Sample, Trend, Vec<f32>)> {
    let mut v: Vec<_> = SAMPLES.iter().map(|x| (x, x.trend, x.days.to_vec())).collect();
    v.sort_by_key(|(_, trend, _)| trend.moved());
    v
}

/// The cause, if the trend moved and the cause is about where you are.
fn cause(s: &State, x: &Sample, trend: &Trend) -> Option<&'static str> {
    let here = s.level() != Scope::Repo || x.about.is_empty() || x.about.contains(&s.repo());
    (here && trend.moved() != Moved::Same && !x.cause.is_empty()).then_some(x.cause)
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
            let why = match (moved, cause(s, x, trend)) {
                (Moved::Same, _) => "No change worth a line.",
                (_, Some(c)) => c,
                (_, None) => x.what,
            };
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
    let mut side = col()
        .key("insight-detail")
        .w_full()
        .gap(ui::sp::X3)
        .child(t(trend.name, ui::strong(), p.ink))
        .child(ui::sparkline(days, p.accent).help(format!("{}, the last {} days", trend.name, days.len())))
        .child(ui::kv("This week", trend.unit.write(trend.now), &p))
        .child(ui::kv("Last week", trend.unit.write(trend.before), &p))
        .child(ui::para(x.what, p.muted));
    if let Some(c) = cause(s, x, trend) {
        side = side.child(ui::para(c, p.ink));
    }
    let rows = ui::rows(s, "insight-list", "fold-insights", items, "More trends.", &p);
    let at = if s.level() == Scope::Repo { s.repo().to_string() } else { s.org.name.to_string() };
    let moved: Vec<&Trend> = all.iter().map(|(_, trend, _)| trend).filter(|trend| trend.moved() != Moved::Same).collect();
    let count = |m: Moved| all.iter().filter(|(_, trend, _)| trend.moved() == m).count();
    let tally: Vec<String> = [(count(Moved::Worse), "worse"), (count(Moved::Better), "better"), (count(Moved::Same), "held")]
        .into_iter()
        .filter(|&(n, _)| n > 0)
        .map(|(n, w)| format!("{n} {w}"))
        .collect();
    // A phone shows lines of about 60 characters: the tally goes when it would run past that.
    let line = match moved.first() {
        None => "Nothing moved since last week.".to_string(),
        Some(first) => {
            let long = format!("{} In all: {}.", first.sentence(), tally.join(", "));
            if long.chars().count() <= 60 { long } else { first.sentence() }
        }
    };
    col().key("insights").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Insights", &at, "insights", &p)).child(ui::ask_q(
        s,
        "insights",
        Some(crate::choices::statement(&line, count(Moved::Worse) > 0)),
        None,
        || ui::split(s, "insights-body", rows, side, 380.0, 480.0, false, &p),
        &p,
    ))
}

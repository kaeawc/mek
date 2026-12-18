//! Main and queue: is main green, and if not which merge broke it and who is on it. Then running
//! and waiting jobs, machines against the plan's limit, this month's spend, main's runs and the
//! flaky tests with their owners.

use rune::{Cx, El, col, row};

use crate::State;
use crate::activity::Status;
use crate::fold::{self, Class};
use crate::surfaces::Surface;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "queue", render }
}

const RUNS: usize = 240;

const QUEUE: &[(&str, &str, &str, &str)] = &[
    ("running", "batch #416 + #418 on main", "test-e2e, test-postgres", "1m 04s"),
    ("running", "#412 patchset 3", "lint, test-e2e", "0m 21s"),
    ("waiting", "#415 (stacked on #412)", "waits for #412 to land", "—"),
];

const FLAKY: &[(&str, &str, &str)] = &[
    ("ledger::sync::retries_backoff", "Ana Lima", "2 fails / 9 runs on the same inputs"),
    ("gateway::limits::burst_window", "waaagh-fix (g-21, for Ana Lima)", "1 fail / 14 runs"),
    ("site::links::external_ok", "Sam Rivera", "3 fails / 30 runs; network in a test"),
];

fn red(i: usize) -> bool {
    (2..=4).contains(&i) || i % 37 == 11
}

fn run_row(i: usize, on: bool, p: Pal) -> El {
    let n = 8815 - i as u32;
    let red = red(i);
    let merges =
        if i.is_multiple_of(3) { format!("#{} + #{}", 409 - i as u32 / 3, 410 - i as u32 / 3) } else { format!("#{}", 409 - i as u32 / 3) };
    let reused = 3 + (i * 7) % 6;
    let ran = 1 + (i * 3) % 3;
    let secs = 38 + (i * 13) % 90;
    let cents = 4 + (i * 11) % 19;
    let inner = ui::cells(&[
        (24.0, ui::status(if red { Status::Error } else { Status::Done }, &p)),
        (0.0, t(format!("Run {n} · {merges}"), ui::body(), p.ink)),
    ])
    .help(format!(
        "{:07x} · {reused} reused, {ran} ran · {}m {:02}s · ${}.{:02}",
        0x9f3c2a1_u32.wrapping_sub(i as u32 * 7919),
        secs / 60,
        secs % 60,
        cents / 100,
        cents % 100
    ));
    ui::select_row(format!("run-{n}"), i, on, &p, inner.h(ui::row_h(32.0)))
}

/// main's pass rate per day, the last two weeks.
const HEALTH: &[f32] = &[1.0, 1.0, 0.96, 1.0, 1.0, 0.92, 1.0, 1.0, 1.0, 0.97, 1.0, 1.0, 0.88, 0.4];
/// Jobs waiting, per hour today.
const DEPTH: &[f32] = &[0.0, 1.0, 1.0, 3.0, 2.0, 4.0, 2.0, 1.0, 3.0];
/// Flaky failures per day.
const FLAKES: &[f32] = &[1.0, 0.0, 2.0, 0.0, 1.0, 1.0, 1.0];

/// The live trend once the feed has one, the sample before.
fn live_or<'a>(live: &'a [f32], sample: &'a [f32]) -> &'a [f32] {
    if live.len() >= 2 { live } else { sample }
}

fn spark_row(label_text: &str, values: &[f32], c: rune::Color, p: &Pal) -> El {
    row().w_full().h(28.0).gap(ui::sp::X3).center_y().child(t(label_text, ui::small(), p.muted).grow(1.0)).child(ui::sparkline(values, c))
}

fn side(s: &State, p: &Pal) -> El {
    let flaky = || {
        let mut c = col().w_full().gap(ui::sp::X1);
        for (test, owner, evidence) in FLAKY {
            c = c.child(
                ui::cells(&[(0.0, t(*test, ui::body(), p.ink)), (140.0, t(*owner, ui::small(), p.muted))]).help(evidence.to_string()),
            );
        }
        c
    };
    let trends = || {
        ui::facts(
            "trends, last 7 days",
            &[
                ("Median main run", "1m 48s (was 2m 31s)".into()),
                ("Reuse", "71% of jobs".into()),
                ("Flaky failures", "6 of 412 runs".into()),
                ("Machines", "3 of 4 in use (plan: Team)".into()),
                ("Spend", "$14.82 of $25.00 · forecast $21.40".into()),
            ],
            p,
        )
    };
    col()
        .key("queue-side")
        .w_full()
        .gap(ui::sp::X2)
        .child(spark_row("main health", live_or(&s.feed.series.health, HEALTH), p.ok, p))
        .child(spark_row("Queue depth", live_or(&s.feed.series.depth, DEPTH), p.accent, p))
        .child(spark_row("Flakes", FLAKES, p.warn, p))
        .child(ui::more(s, "queue-flaky", "Flaky tests · 3", flaky, p))
        .child(ui::more(s, "queue-trends", "All numbers", trends, p))
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let queue = || {
        let mut c = col().w_full().gap(ui::sp::X1);
        for (i, (state, what, jobs, time)) in QUEUE.iter().enumerate() {
            c = c.child(
                ui::cells(&[
                    (24.0, ui::status(if *state == "running" { Status::Working } else { Status::Idle }, &p)),
                    (0.0, t(*what, ui::body(), p.ink)),
                ])
                .help(format!("{jobs} · {time}"))
                .key(format!("queued-{i}")),
            );
        }
        c
    };
    let cause = || {
        ui::facts_el(
            "which merge broke main",
            vec![
                ("First red", ui::Fact::At(ui::ago_min(40), "run 8813, covering #409 + #411".into())),
                ("Bisected", ui::Fact::Words("#409 alone fails ledger::sync::post_order; #411 passes".into())),
                ("Issue", ui::Fact::At(ui::ago_min(37), "#77, opened by mek".into())),
                ("Merging", ui::Fact::Words("continues: the queue tests on main without #409's hunk".into())),
            ],
            &p,
        )
    };
    let red_main = col()
        .key("main-red")
        .w_full()
        .gap(ui::sp::X2)
        .child(ui::agent_text("waaagh-fix", "g-21", "On #77: reverting one hunk of #409.", &p))
        .child(ui::more(s, "queue-cause", "Which merge broke it", cause, &p));
    let f = fold::fold(RUNS, usize::MAX, |i| {
        if red(i) {
            Class::Decide(i as u32)
        } else {
            Class::Fold { group: "green runs", why: "Each passed. Hover a run for its timing and reuse." }
        }
    })
    .fit(ui::rows_here());
    let runs = ui::folded_list(s, "main-runs", &f, 32.0, run_row, &p);
    col().key("queue").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Main and queue", s.repo(), "queue", &p)).child(ui::ask(
        s,
        "queue",
        Some(ui::sparkline(live_or(&s.feed.series.health, HEALTH), p.ok).help("main health")),
        || {
            ui::split(
                s,
                "queue-body",
                col().w_full().gap(ui::sp::X4).child(red_main).child(runs).child(ui::more(
                    s,
                    "queue-now",
                    "Running and waiting · 3",
                    queue,
                    &p,
                )),
                side(s, &p),
                340.0,
                520.0,
                false,
                &p,
            )
        },
        &p,
    ))
}

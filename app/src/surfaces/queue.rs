//! Main and queue: is main green, and if not which merge broke it, what fails and who is on it,
//! asked first (`mek_ux::queue`). Then the queue in landing order, each saying why it is where it
//! is; machines against the plan's limit; main's runs; flaky tests fold with their owners.

use rune::{Cx, El, col, row};

use mek_ux::queue::{Broken, Entry};

use crate::State;
use crate::activity::Status;
use crate::fold::{self, Class};
use crate::surfaces::Surface;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "queue", render }
}

const RUNS: usize = 240;

/// The queue in landing order.
const QUEUE: &[Entry] = &[
    Entry { what: "#417 Fix needless borrow", running: true, why: "lands first: it fixes main" },
    Entry { what: "batch #416 + #418", running: false, why: "waits on #417" },
    Entry { what: "#412 Prorate invoices on plan change", running: true, why: "waits on review" },
    Entry { what: "#415 stacked on #412", running: false, why: "waits for #412 to land" },
];

/// The queue of a repository whose main is green.
const QUEUE_GREEN: &[Entry] = &[Entry { what: "#31 Pricing page copy", running: true, why: "lands when its checks pass" }];

/// Why ledger's main is red, and who is fixing it.
const BROKEN: Broken = Broken { by: 409, check: "lint", fix: Some(("waaagh-ops", 417)) };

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
    let main_red = crate::surfaces::repos::health(s.repo()).red;
    let list = if main_red { QUEUE } else { QUEUE_GREEN };
    let mut queue = col().key("queue-order").w_full().gap(ui::sp::X1).child(ui::section("queue-head", "The queue, in landing order", &p));
    let open = s.is_open("fold-queue");
    for (i, e) in list.iter().enumerate() {
        if i == ui::budget(list.len()) {
            queue = queue.child(ui::fold_line("fold-queue", crate::fold::more_line(list.len() - i), "Later in the queue.", open, &p));
            if !open {
                break;
            }
        }
        queue = queue.child(
            ui::cells(&[
                (24.0, ui::status(if e.running { Status::Working } else { Status::Idle }, &p)),
                (0.0, t(e.what, ui::body(), p.ink)),
                (200.0, t(e.why, ui::small(), p.muted)),
            ])
            .key(format!("queued-{i}")),
        );
    }
    let machines = col()
        .key("queue-machines")
        .w_full()
        .gap(ui::sp::X2)
        .child(ui::section("machines-head", "Machines", &p))
        .child(ui::meter("machines-busy", 0.75, p.accent, &p))
        .child(t("3 of 4 busy · reuse answered 71% of jobs this week", ui::small(), p.muted));
    let cause = || {
        ui::facts_el(
            "which merge broke main",
            vec![
                ("First red", ui::Fact::At(ui::ago_min(40), "run 8813, covering #409 + #411".into())),
                ("Bisected", ui::Fact::Words("#409 alone fails lint; #411 passes".into())),
                ("Fix", ui::Fact::At(ui::ago_min(30), "#417 opened by waaagh-ops".into())),
                ("Merging", ui::Fact::Words("waits for #417: it lands first".into())),
            ],
            &p,
        )
    };
    let red_main = col()
        .key("main-red")
        .w_full()
        .gap(ui::sp::X2)
        .child(ui::kv_when("Broke it", ui::ago_min(42), "#409 Round refunds merged", &p))
        .child(ui::kv("Failing", "lint: needless borrow, src/billing/period.rs:41", &p))
        .child(ui::agent_text("waaagh-ops", "grant g-ops-3", "Fixing it in #417: 1 of 3 jobs done.", &p))
        .child(ui::more(s, "queue-cause", "How mek found the merge", cause, &p));
    let line = mek_ux::queue::question(main_red.then_some(BROKEN), list);
    let f = fold::fold(RUNS, usize::MAX, |i| {
        if red(i) {
            Class::Decide(i as u32)
        } else {
            Class::Fold { group: "green runs", why: "Each passed. Hover a run for its timing and reuse." }
        }
    })
    .fit(ui::rows_here());
    let runs = ui::folded_list(s, "main-runs", &f, 32.0, run_row, &p);
    col().key("queue").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Main and queue", s.repo(), "queue", &p)).child(ui::ask_q(
        s,
        "queue",
        Some(crate::choices::statement(&line, main_red)),
        Some(ui::sparkline(live_or(&s.feed.series.health, HEALTH), p.ok).help("main health")),
        || {
            ui::split(
                s,
                "queue-body",
                {
                    let mut c = col().w_full().gap(ui::sp::X4);
                    if main_red {
                        c = c.child(red_main);
                    }
                    c.child(queue).child(machines).child(ui::more(s, "queue-runs", "main's runs", move || runs, &p))
                },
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

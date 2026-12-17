//! Billing: the month on one line (spend so far, the forecast and the limit), then the bill by
//! unit with mek's cost and the markup, by repository, by grant, and what GitHub would charge.
//! At the limit work waits; nothing is billed past it.

use rune::{Cx, El, col, row};

use crate::State;
use crate::surfaces::Surface;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "billing", render }
}

/// Unit, quantity, mek's cost, markup, price.
const UNITS: &[(&str, &str, &str, &str, &str)] = &[
    ("Base plan: Team", "concurrency 4, email support", "$5.00", "—", "$5.00"),
    ("Machine time, shared-cpu-2x", "41.2 h", "$5.98", "+$1.79", "$7.77"),
    ("Machine time, performance-4x", "2.1 h", "$1.06", "+$0.32", "$1.38"),
    ("Cache storage", "18.4 GB-month", "$0.37", "+$0.11", "$0.48"),
    ("Artifact storage", "6.2 GB-month", "$0.12", "+$0.04", "$0.16"),
    ("Egress", "3.1 GB", "$0.02", "+$0.01", "$0.03"),
];

const BY_REPO: &[(&str, &str, &str)] =
    &[("ledger", "$8.94", "reuse saved $6.10"), ("gateway", "$4.71", "reuse saved $2.88"), ("site", "$1.17", "reuse saved $0.68")];

const BY_GRANT: &[(&str, &str, &str)] = &[
    ("g-17 waaagh-impl (Sam Rivera)", "$6.20 of $10.00", "queues at its limit"),
    ("g-21 waaagh-fix (Ana Lima)", "$2.05 of $5.00", ""),
    ("g-ops-3 waaagh-ops (Sam Rivera)", "$0.94 of $3.00", "asked for a higher tenant limit"),
];

/// Spend by day this month, in dollars.
const SPEND: &[f32] = &[0.9, 1.6, 2.4, 3.1, 4.4, 5.0, 5.9, 6.8, 7.5, 8.9, 9.6, 10.4, 11.2, 12.1, 12.9, 13.6, 14.82];

/// The items that move the bill; the small ones fold into one line.
const SHOWN: usize = 3;

fn table(s: &State, p: &Pal) -> El {
    let mut c = col().key("units").w_full().gap(ui::sp::X1);
    let open = s.is_open("fold-units");
    for (n, (unit, used, cost, markup, price)) in UNITS.iter().enumerate() {
        if n == SHOWN {
            c = c.child(ui::fold_line(
                "fold-units",
                format!("{} more · $0.67", UNITS.len() - SHOWN),
                "The small items. Prices are mek's cost × 1.3.",
                open,
                p,
            ));
            if !open {
                break;
            }
        }
        c = c.child(
            ui::cells(&[(0.0, t(*unit, ui::body(), p.ink)), (120.0, t(*used, ui::small(), p.muted)), (64.0, t(*price, ui::body(), p.ink))])
                .help(format!("mek pays {cost} · markup {markup}")),
        );
    }
    c.child(
        ui::cells(&[(0.0, t("Total so far", ui::strong(), p.ink)), (120.0, ui::spacer()), (64.0, t("$14.82", ui::strong(), p.ink))])
            .test_id(""),
    )
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let month = col()
        .key("month")
        .w_full()
        .gap(ui::sp::X2)
        .child(ui::meter("spend-meter", 14.82 / 25.0, p.ok, &p).help("At $25.00 new jobs queue; nothing is billed past it."))
        .child(
            row()
                .w_full()
                .gap(ui::sp::X4)
                .child(t("Forecast $21.40", ui::small(), p.muted))
                .child(ui::sparkline(if s.feed.series.spend.len() >= 2 { &s.feed.series.spend } else { SPEND }, p.ok))
                .child(ui::spacer())
                .child(t("Limit $25.00", ui::small(), p.muted)),
        );
    let repos = || {
        let mut c = col().w_full().gap(ui::sp::X1);
        for (r, cost, saved) in BY_REPO {
            c = c.child(ui::cells(&[
                (0.0, t(*r, ui::body(), p.ink)),
                (70.0, t(*cost, ui::body(), p.ink)),
                (140.0, t(*saved, ui::small(), p.muted)),
            ]));
        }
        c
    };
    let grants = || {
        let mut c = col().w_full().gap(ui::sp::X1);
        for (g, used, note) in BY_GRANT {
            c = c.child(ui::cells(&[(0.0, t(*g, ui::body(), p.agent)), (120.0, t(*used, ui::small(), p.muted))]).help(note.to_string()));
        }
        c
    };
    let github = || {
        ui::facts(
            "the same work on GitHub's runners",
            &[
                ("GitHub would charge", "$38.10 for 2,431 runner-minutes".into()),
                ("mek charged", "$14.82, including the base plan".into()),
                ("Reuse saved", "$9.66: 1,212 jobs answered from earlier results".into()),
                ("Measured", "from this month's runs, 2026-12-01 to today".into()),
            ],
            &p,
        )
    };
    let limit = || {
        ui::para(
            "At $25.00 new jobs queue until the limit is raised or the month resets; running jobs finish, and nothing is billed past it. Billing admins are told at $20.00 and at the limit.",
            p.muted,
        )
    };
    let request = ui::agent_text("waaagh-ops", "g-ops-3", "Asks to raise the limit to $40 for two release branches.", &p);
    col().key("billing").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Billing", "December", "billing", &p)).child(ui::ask(
        s,
        "billing",
        Some(ui::sparkline(if s.feed.series.spend.len() >= 2 { &s.feed.series.spend } else { SPEND }, p.ok).help("Spend this month")),
        || {
            ui::split(
                s,
                "billing-body",
                col().w_full().gap(ui::sp::X4).child(month).child(table(s, &p)).child(ui::more(
                    s,
                    "billing-limit",
                    "At the limit",
                    limit,
                    &p,
                )),
                col()
                    .w_full()
                    .gap(ui::sp::X3)
                    .child(request)
                    .child(ui::more(s, "billing-repos", "By repository", repos, &p))
                    .child(ui::more(s, "billing-grants", "Agent grants · 3", grants, &p))
                    .child(ui::more(s, "billing-github", "Versus GitHub", github, &p)),
                440.0,
                520.0,
                false,
                &p,
            )
        },
        &p,
    ))
}

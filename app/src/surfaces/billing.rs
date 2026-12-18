//! Billing opens on whether the month fits its limit (owner, 2026-12-18, from the organization
//! pages canvas): the forecast in a sentence (`mek_ux::spend`), the spend against the limit, then
//! the one decision, an agent's request to raise it. Below: where the money went by repository,
//! then the bill by unit with mek's cost and the markup, the agent grants, and GitHub's price.
//! At the limit work waits; nothing is billed past it.

use mek_ux::spend::{Fits, dollars};
use rune::{Cx, El, Tx, col, el, row};

use crate::State;
use crate::choices::{ASKED, ASKED_ADDS, MONTH};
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

/// Each repository's spend this month and what reuse saved it, most first.
const BY_REPO: &[(&str, &str, &str)] =
    &[("ledger", "$8.94", "reuse saved $6.10"), ("gateway", "$4.71", "reuse saved $2.88"), ("site", "$1.17", "reuse saved $0.68")];

fn open_repo(s: &mut State, i: usize, tx: &mut Tx) {
    if let Some((r, _, _)) = BY_REPO.get(i) {
        s.go_repo(r, tx);
    }
}

const BY_GRANT: &[(&str, &str, &str)] = &[
    ("g-17 waaagh-impl (Sam Rivera)", "$6.20 of $10.00", "queues at its limit"),
    ("g-21 waaagh-fix (Ana Lima)", "$2.05 of $5.00", ""),
    ("g-ops-3 waaagh-ops (Sam Rivera)", "$0.94 of $3.00", "asked for a higher tenant limit"),
];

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
        // What mek pays and the markup, on the row where there is room; a phone has it on hover.
        let mut cols = vec![(0.0, t(*unit, ui::body(), p.ink)), (120.0, t(*used, ui::small(), p.muted))];
        if !ui::phone() {
            cols.push((110.0, t(format!("{cost} {markup}"), ui::small(), p.muted)));
        }
        cols.push((64.0, t(*price, ui::body(), p.ink)));
        c = c.child(ui::cells(&cols).help(format!("mek pays {cost} · markup {markup}")));
    }
    c.child(
        ui::cells(&if ui::phone() {
            vec![(0.0, t("Total so far", ui::strong(), p.ink)), (120.0, ui::spacer()), (64.0, t("$14.82", ui::strong(), p.ink))]
        } else {
            vec![
                (0.0, t("Total so far", ui::strong(), p.ink)),
                (120.0, ui::spacer()),
                (110.0, ui::spacer()),
                (64.0, t("$14.82", ui::strong(), p.ink)),
            ]
        })
        .test_id(""),
    )
}

/// Spend so far, then the rest of the forecast, against the limit, colored by where the month
/// lands. Flat colors, no gradient.
fn forecast_meter(p: &Pal) -> El {
    let c = match MONTH.fits() {
        Fits::Under => p.ok,
        Fits::Near => p.warn,
        Fits::Over => p.bad,
    };
    let spent = MONTH.share(MONTH.spent);
    let to_come = (MONTH.share(MONTH.forecast) - spent).max(0.0);
    row()
        .key("spend-meter")
        .w_full()
        .h(6.0)
        .radius(3.0)
        .fill(p.line)
        .help(format!(
            "{} so far; about {} by the month's end; the limit is {}",
            dollars(MONTH.spent),
            dollars(MONTH.forecast),
            dollars(MONTH.limit)
        ))
        .child(el().h(6.0).fill(c).grow(spent.max(0.0001)))
        .child(el().h(6.0).fill(c.alpha(0.35)).grow(to_come.max(0.0001)))
        .child(el().h(6.0).grow((1.0 - spent - to_come).max(0.0001)))
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let month = col()
        .key("month")
        .w_full()
        .gap(ui::sp::X2)
        .padding(ui::sp::X4)
        .radius(ui::RADIUS)
        .border(1.0, p.line)
        .child(
            row()
                .w_full()
                .gap(ui::sp::X3)
                .child(t(format!("{} so far", dollars(MONTH.spent)), ui::body(), p.ink))
                .child(ui::spacer())
                .child(t(format!("limit {}", dollars(MONTH.limit)), ui::small(), p.muted)),
        )
        .child(forecast_meter(&p))
        .child(ui::para("At the limit jobs queue; running ones finish.", p.muted))
        .child(ui::para(format!("Admins hear at {} and at the limit.", dollars(MONTH.warn_at)), p.muted));
    let raised = MONTH.with(ASKED_ADDS).clause();
    let request = col()
        .w_full()
        .gap(ui::sp::X1)
        .child(ui::agent_text(
            "waaagh-ops",
            "g-ops-3",
            &format!("Asks for a {} limit: two release branches add about {}.", dollars(ASKED), dollars(ASKED_ADDS)),
            &p,
        ))
        .child(ui::para(format!("With them, {raised}"), p.muted));
    let items: Vec<El> = BY_REPO
        .iter()
        .map(|(r, cost, saved)| {
            let mut c = row().w_full().gap(ui::sp::X3).center_y().child(t(*r, ui::body(), p.ink).grow(1.0).shrink());
            if !ui::phone() {
                c = c.child(t(*saved, ui::small(), p.muted));
            }
            c.child(t(*cost, ui::body(), p.ink))
        })
        .collect();
    let grants = || {
        let mut c = col().w_full().gap(ui::sp::X1);
        for (g, used, note) in BY_GRANT {
            c = c.child(ui::cells(&[(0.0, t(*g, ui::body(), p.agent)), (120.0, t(*used, ui::small(), p.muted))]).help(note.to_string()));
        }
        c
    };
    let github = ui::facts(
        "the same work on GitHub's runners",
        &[
            ("GitHub would charge", "$38.10 for 2,431 runner-minutes".into()),
            ("mek charged", "$14.82, with the base plan".into()),
            ("Reuse saved", "$9.66: 1,212 jobs answered".into()),
            ("Measured", "this month's runs, Dec 1 to today".into()),
        ],
        &p,
    );
    let q = crate::choices::question("billing");
    col().key("billing").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Billing", "December", "billing", &p)).child(ui::ask_q(
        s,
        "billing",
        q,
        Some(col().w_full().gap(ui::sp::X3).child(month).child(request)),
        || {
            let side = col().w_full().gap(ui::sp::X3).child(github).child(ui::para("Prices are mek's cost × 1.3.", p.muted));
            ui::split(
                s,
                "billing-body",
                col()
                    .w_full()
                    .gap(ui::sp::X4)
                    .child(ui::section("billing-where", "Where it went", &p))
                    .child(ui::rows_to(s, "billing-repos", "fold-billing-repos", items, "Smaller repositories.", Some(open_repo), &p))
                    .child(ui::more(s, "billing-units", "The bill by unit", || table(s, &p), &p))
                    .child(ui::more(s, "billing-grants", "Agent grants · 3", grants, &p)),
                side,
                380.0,
                480.0,
                false,
                &p,
            )
        },
        &p,
    ))
}

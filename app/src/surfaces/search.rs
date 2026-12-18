//! Search: every repository you can read, on main unless you ask for a ref. It answers first: where
//! the symbol is defined, what it does and what tests run it; then where it is used, and the open
//! changes that touch it. tot decides when to widen to public code and runs a small
//! public search alongside; public results stand apart, folded.

use rune::{Cx, El, col, row};

use crate::State;
use crate::surfaces::Surface;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "search", render }
}

const YOURS: &[(&str, &str, &str, &str)] = &[
    ("ledger", "src/billing/invoice.rs:11", "pub fn charge_customer(ledger: &mut Ledger, invoice: &Invoice)", "definition · precise"),
    ("ledger", "src/api/invoices.rs:88", "let entry = charge_customer(&mut ledger, &inv)?;", "reference · precise"),
    ("ledger", "src/sync/retry.rs:41", "charge_customer(ledger, invoice).map_err(SyncError::Charge)", "reference · precise"),
    ("ledger", "tests/e2e.rs:302", "let e = charge_customer(&mut l, &fixture).expect(\"charged\");", "reference · precise"),
    (
        "gateway",
        "src/billing_hook.rs:17",
        "// forwards to ledger's charge_customer over the internal route",
        "text · no index for gateway@main yet",
    ),
];

const PUBLIC: &[(&str, &str, &str)] = &[
    ("tallyworks/tally-core", "src/charge.rs:54", "pub fn charge_customer(book: &mut Book, bill: &Bill) -> Result<Posting>"),
    ("ostrich-labs/period", "src/prorate.rs:12", "pub fn prorate_days(used: u32, whole: u32, cents: u64) -> Option<u64>"),
];

fn result(key: String, repo: &str, at: &str, line: &str, how: &str, public: bool, p: &Pal) -> El {
    col()
        .key(key)
        .test_id(ui::ROW_ID)
        .w_full()
        .py(ui::sp::X2)
        .gap(ui::sp::X1)
        .help(how.to_string())
        .child(t(format!("{repo} · {at}"), ui::small(), if public { p.muted } else { p.accent }))
        .child(ui::code(line.to_string(), p.ink))
}

/// One of your results, selectable: the detail pane previews its file around the match.
fn pick(i: usize, sel: usize, r: &(&'static str, &'static str, &'static str, &'static str), p: &Pal) -> El {
    let (repo, at, line, how) = *r;
    ui::link_row(format!("yours-{i}"), i, i == sel, p, result(format!("yours-{i}-r"), repo, at, line, how, false, p).test_id(""))
        .label(format!("{repo} {at}"))
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            s.repo = repo.into();
            s.go_at(mek_ux::Scope::Repo, "code", tx);
        })
}

/// The selected result's file around the match, the matching line highlighted.
fn preview(r: &(&str, &str, &str, &str), p: &Pal) -> El {
    let (repo, at, line, how) = *r;
    let n: usize = at.rsplit(':').next().and_then(|n| n.parse().ok()).unwrap_or(1);
    let mut lines = col().key("search-preview-lines").w_full().py(ui::sp::X2).gap(1.0).radius(ui::RADIUS).fill(p.raised);
    let around = ["", "    // …", line, "    // …", ""];
    for (k, l) in around.iter().enumerate() {
        let at_line = (n + k).saturating_sub(2);
        let hit = k == 2;
        lines = lines.child(
            row()
                .key(format!("search-preview-{k}"))
                .w_full()
                .px(ui::sp::X3)
                .gap(ui::sp::X3)
                .min_h(22.0)
                .center_y()
                .fill(if hit { p.warn.alpha(0.18) } else { rune::Color::TRANSPARENT })
                .help(if hit { "cited" } else { "" })
                .child(t(at_line.to_string(), ui::mono(), p.muted).w(28.0))
                .child(t(*l, ui::mono(), if hit { p.ink } else { p.muted }).shrink()),
        );
    }
    col().key("search-preview").w_full().gap(ui::sp::X3).child(t(format!("{repo} · {at}"), ui::strong(), p.ink)).child(lines).child(t(
        how,
        ui::small(),
        p.muted,
    ))
}

/// The answer: the definition, what it does, the tests that run it and the open change that calls it.
fn answer(p: &Pal) -> El {
    let (repo, at, line, _) = YOURS[0];
    col()
        .key("search-answer")
        .w_full()
        .px(ui::sp::X4)
        .py(ui::sp::X3)
        .gap(ui::sp::X2)
        .radius(ui::RADIUS)
        .fill(p.raised)
        .border(1.0, p.line)
        .child(t(format!("Defined in {repo} · {at}"), ui::small(), p.muted))
        .child(ui::code(line.to_string(), p.ink))
        .child(ui::para(
            "Charges a customer for an invoice and writes the entry to the ledger. One test runs it (tests/e2e.rs:302); open change #412 calls it from src/api/invoices.rs.",
            p.ink,
        ))
}

/// The open changes that touch the symbol: each opens.
fn touching(p: &Pal) -> El {
    let line = row()
        .w_full()
        .min_h(ui::hit(40.0))
        .gap(ui::sp::X3)
        .center_y()
        .child(t("#412 Prorate invoices on plan change", ui::body(), p.ink).grow(1.0).shrink())
        .child(t("ledger · waits on you", ui::small(), p.warn));
    ui::section("search-changes", "Changes that touch it · 1", p).child(
        row()
            .key("search-change-412")
            .test_id(ui::ROW_ID)
            .role("link")
            .focusable(true)
            .w_full()
            .px(ui::sp::X2)
            .radius(ui::RADIUS)
            .hover(p.ink.alpha(0.05))
            .label("#412 Prorate invoices on plan change")
            .child(line)
            .on_press(|s: &mut State, tx: &mut rune::Tx| {
                s.repo = "ledger".into();
                s.go_change(412, tx);
            }),
    )
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let query = row()
        .key("search-query")
        .w_full()
        .h(ui::hit(36.0))
        .px(ui::sp::X3)
        .gap(ui::sp::X3)
        .center_y()
        .radius(ui::RADIUS)
        .border(1.0, p.line)
        .help("Every repository you can read, on main")
        .child(t("charge_customer", ui::mono(), p.ink).grow(1.0).shrink())
        .child(t("main", ui::small(), p.faint));
    let mut yours = col().key("search-yours").w_full().gap(ui::sp::X1).child(answer(&p)).child(ui::section(
        "search-used",
        &format!("The definition and {} uses", YOURS.len() - 1),
        &p,
    ));
    let precise: Vec<_> = YOURS.iter().enumerate().filter(|(_, r)| !r.3.starts_with("text")).collect();
    let open = s.is_open("fold-text");
    let sel = s.selected().min(YOURS.len() - 1);
    let shown = ui::budget(YOURS.len());
    for (i, r) in precise.iter().take(shown) {
        yours = yours.child(pick(*i, sel, r, &p));
    }
    let rest: Vec<_> =
        precise.iter().skip(shown).copied().chain(YOURS.iter().enumerate().filter(|(_, r)| r.3.starts_with("text"))).collect();
    if !rest.is_empty() {
        yours = yours.child(ui::fold_line(
            "fold-text",
            crate::fold::more_line(rest.len()),
            "Lower ranked, or text matches where there is no index yet.",
            open,
            &p,
        ));
    }
    if open {
        for (i, r) in rest {
            yours = yours.child(pick(i, sel, r, &p));
        }
    }
    let yours = yours.child(touching(&p));
    let public = || {
        let mut c = col().key("search-public").w_full().gap(ui::sp::X1);
        for (i, (repo, at, line)) in PUBLIC.iter().enumerate() {
            c = c.child(result(format!("public-{i}"), &format!("public · {repo}"), at, line, "public · text", true, &p));
        }
        c
    };
    col().key("search").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Search", "", "search", &p)).child(ui::ask(
        s,
        "search",
        None,
        || {
            col().w_full().gap(ui::sp::X4).child(query).child(ui::split(
                s,
                "search-body",
                yours,
                col().w_full().gap(ui::sp::X4).child(preview(&YOURS[sel], &p)).child(ui::more(
                    s,
                    "search-public-more",
                    "Public code · 2",
                    public,
                    &p,
                )),
                440.0,
                520.0,
                false,
                &p,
            ))
        },
        &p,
    ))
}

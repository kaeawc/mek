//! Code: the tree at main with a mark on each folder and file (coverage, open changes, a check it
//! fails), to find where to look; the entry you open asks the one thing worth knowing about it
//! (`mek_ux::code`), and its file shows with overlays on by default: coverage from main's latest
//! run, blame with provenance, owners and the policy rules that match, and open changes touching
//! it. Definitions and references come from the index job, exact for the commit on screen.

use mek_ux::code::{Entry, under};
use rune::{Cx, El, col, memo, row};

use crate::State;
use crate::surfaces::Surface;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "code", render }
}

/// The tree at main, in order: each folder before what it holds.
const TREE: &[Entry] = &[
    Entry { path: "src/billing/", covered: 81, changes: &[], owners: "Sam Rivera, Ana Lima", broke: None },
    Entry { path: "src/billing/invoice.rs", covered: 87, changes: &[412, 415], owners: "Sam Rivera, Ana Lima", broke: None },
    Entry { path: "src/billing/period.rs", covered: 64, changes: &[], owners: "Ana Lima", broke: Some((409, 41, "lint")) },
    Entry { path: "src/billing/refund.rs", covered: 93, changes: &[412], owners: "Sam Rivera", broke: None },
    Entry { path: "src/export/", covered: 98, changes: &[], owners: "Lee Park", broke: None },
    Entry { path: "src/export/csv.rs", covered: 98, changes: &[], owners: "Lee Park", broke: None },
    Entry { path: "migrations/", covered: 100, changes: &[], owners: "Ana Lima", broke: None },
    Entry { path: "migrations/0041_refund_days.sql", covered: 100, changes: &[], owners: "Ana Lima", broke: None },
];

/// The entry open, and the file shown for it: a folder shows its first file.
fn opened(s: &State) -> (usize, &'static Entry, &'static Entry) {
    let i = s.selected().min(TREE.len() - 1);
    let e = &TREE[i];
    let file = if e.is_dir() { under(TREE, i).iter().find(|f| !f.is_dir()).unwrap_or(e) } else { e };
    (i, e, file)
}

/// The tree, each entry with its mark; a file in a folder sits one step in.
fn tree(s: &State, p: &Pal) -> El {
    let sel = s.selected().min(TREE.len() - 1);
    let mut c = col().key("code-tree").role("listbox").w_full().gap(2.0).child(ui::section("code-tree-head", "Files at main", p));
    let open = s.is_open("fold-code-tree");
    for (i, e) in TREE.iter().enumerate() {
        if i == ui::budget(TREE.len()) {
            c = c.child(ui::fold_line("fold-code-tree", crate::fold::more_line(TREE.len() - i), "The rest of the tree.", open, p));
            if !open {
                break;
            }
        }
        let tone = if e.alarm(under(TREE, i)) { p.bad } else { p.muted };
        let name = if e.is_dir() { e.path } else { e.name() };
        let inner = col()
            .w_full()
            .py(ui::sp::X1)
            .pl(if e.is_dir() { 0.0 } else { ui::sp::X4 })
            .gap(2.0)
            .child(t(name, ui::mono(), if e.is_dir() { p.accent } else { p.ink }))
            .child(t(e.marks_with(under(TREE, i)), ui::small(), tone));
        c = c.child(ui::select_row(format!("code-tree-{i}"), i, i == sel, p, inner).help(format!("owned by {}", e.owners)));
    }
    c
}

const SOURCE: &[&str] = &[
    "use crate::ledger::{Entry, Ledger};",
    "use crate::period::Period;",
    "",
    "/// What a customer owes for the part of a period they were on a plan.",
    "pub fn prorate(price: Cents, used: Period, whole: Period) -> Result<Cents, ProrateError> {",
    "    let days = used.days().checked_mul(price.get()).ok_or(ProrateError::Overflow)?;",
    "    let share = days.checked_div(whole.days()).ok_or(ProrateError::EmptyPeriod)?;",
    "    Ok(Cents::new(share))",
    "}",
    "",
    "pub fn charge_customer(ledger: &mut Ledger, invoice: &Invoice) -> Result<Entry, ChargeError> {",
    "    let amount = invoice.lines.iter().try_fold(Cents::ZERO, |sum, l| sum.checked_add(l.amount))?;",
    "    if amount == Cents::ZERO {",
    "        return Err(ChargeError::Empty);",
    "    }",
    "    ledger.post(invoice.customer, amount, invoice.period)",
    "}",
    "",
];

/// Who wrote a line, as mek can prove it.
const BLAME: &[(&str, &str)] = &[
    ("agent waaagh-impl · g-17", "proven"),
    ("Ana Lima", "credential"),
    ("unaccounted", "unaccounted"),
    ("agent waaagh-impl · g-17", "proven"),
    ("Sam Rivera", "credential"),
];

const LINES: usize = 640;

fn line(i: usize) -> (String, u8) {
    let src = SOURCE[i % SOURCE.len()];
    // 0 uncovered, 1 covered, 2 covered with mutants killed.
    let cov = if src.is_empty() || src.starts_with("use") || src.starts_with("///") || src == "}" {
        3
    } else {
        match i % 11 {
            3 => 0,
            5..=7 => 2,
            _ => 1,
        }
    };
    (src.to_string(), cov)
}

fn line_view(s_overlays: [bool; 4], i: usize, p: Pal) -> El {
    let (src, cov) = line(i);
    let (mark, c, help) = match cov {
        0 => ("○", p.bad, "uncovered: no test ran this line on main's run 8812".to_string()),
        1 => ("●", p.ok, "covered by proration::rounds_down, proration::whole_period (passed)".to_string()),
        2 => ("◆", p.ok, "covered, 6 of 6 mutants killed: proration::rounds_down, e2e::plan_change".to_string()),
        _ => (" ", p.faint, String::new()),
    };
    let (who, kind) = BLAME[(i / 7) % BLAME.len()];
    let mut r = row().key(format!("line-{i}")).w_full().h(20.0).gap(8.0).center_y();
    if s_overlays[0] {
        r = r.child(t(mark, ui::mono(), c).w(14.0).help(help));
    }
    r = r.child(t(format!("{:>4}", i + 1), ui::mono(), p.faint).w(40.0));
    if s_overlays[1] {
        let bc = match kind {
            "proven" => p.agent,
            "unaccounted" => p.warn,
            _ => p.muted,
        };
        r = r.child(t(if i.is_multiple_of(7) { who } else { "" }, ui::small(), bc).w(170.0));
    }
    r.child(t(src, ui::mono(), p.ink).grow(1.0))
}

fn toggle_cov(s: &mut State) {
    s.overlays[0] = !s.overlays[0];
}
fn toggle_blame(s: &mut State) {
    s.overlays[1] = !s.overlays[1];
}
fn toggle_owners(s: &mut State) {
    s.overlays[2] = !s.overlays[2];
}
fn toggle_changes(s: &mut State) {
    s.overlays[3] = !s.overlays[3];
}

fn side(s: &State, p: &Pal) -> El {
    let mut c = col().key("code-side").w_full().gap(ui::sp::X3);
    let ov = s.overlays();
    if ov[2] {
        c = c.child(ui::section("code-owners", "Owners and rules", p).child(ui::kv("Owners", opened(s).2.owners, p)).child(ui::kv(
            "billing-paths",
            "1 person approves",
            p,
        )));
    }
    if ov[3] {
        c = c.child(
            ui::section("code-changes", "Open changes", p).child(ui::kv("#412", "Prorate invoices on plan change", p)).child(ui::kv(
                "#415",
                "Rename Plan::tier to Plan::level",
                p,
            )),
        );
    }
    let index = || {
        ui::facts(
            "index",
            &[
                ("Navigation", "precise, for 9f3c2a1".into()),
                ("Index job", "reused from run 8812".into()),
                ("Coverage", "main's run 8812 · 87% of lines".into()),
                ("Rule pii-types", "type Pii<T>: 1 person approves".into()),
            ],
            p,
        )
    };
    let refs = || {
        col()
            .w_full()
            .child(ui::kv("src/api/invoices.rs:88", "charge_customer(&mut ledger, &inv)", p))
            .child(ui::kv("src/sync/retry.rs:41", "charge_customer(ledger, invoice)", p))
            .child(ui::kv("tests/e2e.rs:302", "charge_customer(&mut l, &fixture)", p))
    };
    c.child(ui::more(s, "code-refs", "References · 3", refs, p)).child(ui::more(s, "code-index", "All facts", index, p))
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let dark = p.dark;
    let ov = s.overlays();
    let toggles = row()
        .w_full()
        .flex_wrap()
        .gap(ui::sp::X1)
        .center_y()
        .child(ui::toggle("ov-coverage", "Coverage", ov[0], &p, toggle_cov))
        .child(ui::toggle("ov-blame", "Who wrote it", ov[1], &p, toggle_blame))
        .child(ui::toggle("ov-owners", "Owners", ov[2], &p, toggle_owners))
        .child(ui::toggle("ov-changes", "Open changes", ov[3], &p, toggle_changes));
    let lines = ui::vlist(
        "code-lines",
        LINES,
        20.0,
        |_s: &State, i| format!("line-{i}").into(),
        move |s: &State, i| {
            let ov = s.overlays();
            memo(format!("code-line-{i}"), (ov, dark), move || line_view(ov, i, ui::pal(dark)))
        },
    );
    let (i, e, file) = opened(s);
    let line = e.question(under(TREE, i));
    let lines = col().w_full().h_full().gap(ui::sp::X2).child(t(file.path, ui::mono(), p.muted).key("code-path")).child(lines);
    let body = if ui::phone() {
        col().w_full().h_full().gap(ui::sp::X3).child(tree(s, &p)).child(ui::wide("code-lines", 560.0, lines).h_full())
    } else {
        row()
            .w_full()
            .h_full()
            .gap(ui::sp::X4)
            .child(col().w(240.0).child(tree(s, &p)))
            .child(ui::wide("code-lines", 560.0, lines).h_full().grow(1.0).shrink())
    };
    col().key("code").w_full().h_full().gap(ui::sp::X3).child(ui::head(s, "Code", file.path, "code", &p)).child(ui::ask_q(
        s,
        "code",
        Some(crate::choices::statement(&line, e.alarm(under(TREE, i)))),
        None,
        || {
            col().w_full().h_full().gap(ui::sp::X3).child(toggles).child(ui::split(
                s,
                "code-body",
                body,
                side(s, &p),
                320.0,
                560.0,
                true,
                &p,
            ))
        },
        &p,
    ))
}

//! Review: first what needs you, at the scope you chose. A breadcrumb zooms from the stack to a
//! file; lenses regroup the same content. Findings look like what they are and name their
//! sources; mechanical changes fold to one verified line; each changed line shows its tests.

use rune::{Cx, El, Tx, col, el, memo, row};

use crate::State;
use crate::surfaces::Surface;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "review", render }
}

const SCOPES: &[&str] = &["stack #410–#415", "#412", "billing", "src/billing/proration.rs"];
const LENSES: &[&str] = &["By change", "By component", "By concern: billing", "Since your last look", "After merge"];

/// What is the reviewer's to decide at each scope: (needs you, covered and folded).
const AT_SCOPE: &[(&str, &str)] = &[
    ("7 hunks need you", "1,388 lines covered"),
    ("3 hunks need you", "41 hunks covered"),
    ("3 hunks need you", "11 hunks covered"),
    ("2 hunks need you", "5 hunks covered"),
];

const DIFF: &[(char, &str)] = &[
    (' ', "pub fn prorate(price: Cents, used: Period, whole: Period) -> Result<Cents, ProrateError> {"),
    ('-', "    let share = used.days() * price.get() / whole.days();"),
    ('+', "    let days = used.days().checked_mul(price.get()).ok_or(ProrateError::Overflow)?;"),
    ('+', "    let share = days.checked_div(whole.days()).ok_or(ProrateError::EmptyPeriod)?;"),
    (' ', "    Ok(Cents::new(share))"),
    (' ', "}"),
    (' ', ""),
    ('+', "pub fn refund_unused(paid: Cents, used: Period, whole: Period) -> Result<Cents, ProrateError> {"),
    ('+', "    let kept = prorate(paid, used, whole)?;"),
    ('+', "    paid.checked_sub(kept).ok_or(ProrateError::Overflow)"),
    ('+', "}"),
    (' ', ""),
];

const DIFF_LINES: usize = 420;

fn select_scope(s: &mut State, d: usize, tx: &mut Tx) {
    s.scope = d;
    tx.instant();
}

fn breadcrumb(s: &State, p: &Pal) -> El {
    let mut r = row().key("breadcrumb").role("navigation").label("Scope").gap(4.0).center_y().min_w(0.0);
    // A phone keeps the last two levels; the rest are behind the breadcrumb's menu.
    let first = if ui::phone() { SCOPES.len() - 2 } else { 0 };
    if first > 0 {
        let open = s.is_open("scope-menu");
        r = r.child(
            row()
                .key("scope-menu")
                .role("button")
                .label("Wider scopes")
                .expanded(open)
                .focusable(true)
                .h(44.0)
                .px(10.0)
                .center_y()
                .radius(ui::RADIUS)
                .border(1.0, p.line)
                .help("Wider scopes")
                .on_press(|s: &mut State| s.toggle_open("scope-menu"))
                .child(t("…", ui::body(), p.muted)),
        );
    }
    for (d, name) in SCOPES.iter().enumerate().skip(first) {
        if d > first || first > 0 {
            r = r.child(t("›", ui::body(), p.faint));
        }
        let on = d == s.scope;
        let mut item = row()
            .key(format!("scope-{d}"))
            .role("link")
            .label(*name)
            .focusable(true)
            .h(ui::hit(24.0))
            .px(6.0)
            .shrink()
            .center_y()
            .radius(ui::RADIUS)
            .fill(if on { p.sel } else { p.bg })
            .on_press(move |s: &mut State, tx: &mut Tx| select_scope(s, d, tx))
            .child(t(*name, ui::label(), if on { p.ink } else { p.muted }).shrink());
        if on {
            item = item.current(rune::Current::Location);
        }
        r = r.child(item);
    }
    if first > 0 && s.is_open("scope-menu") {
        let mut menu = col().key("scope-levels").w_full().gap(2.0);
        for (d, name) in SCOPES.iter().enumerate().take(first) {
            menu = menu.child(
                row()
                    .key(format!("scope-{d}"))
                    .role("link")
                    .label(*name)
                    .focusable(true)
                    .w_full()
                    .h(44.0)
                    .px(10.0)
                    .center_y()
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        s.toggle_open("scope-menu");
                        select_scope(s, d, tx)
                    })
                    .child(t(*name, ui::label(), p.muted)),
            );
        }
        return col().w_full().child(r).child(menu);
    }
    r
}

fn lenses(s: &State, p: &Pal) -> El {
    let mut r = row().key("lenses").role("tablist").gap(ui::sp::X1).center_y();
    for (i, name) in LENSES.iter().enumerate() {
        let on = i == s.lens;
        r = r.child(
            row()
                .key(format!("lens-{i}"))
                .role("tab")
                .label(*name)
                .a11y_selected(on)
                .focusable(true)
                .h(ui::hit(28.0))
                .px(ui::sp::X2)
                .center_y()
                .radius(ui::RADIUS)
                .fill(if on { p.sel } else { rune::Color::TRANSPARENT })
                .on_press(move |s: &mut State| s.lens = i)
                .child(t(*name, ui::label(), if on { p.ink } else { p.muted })),
        );
    }
    r
}

fn needs_you(p: &Pal) -> El {
    col()
        .key("review-needs")
        .w_full()
        .gap(ui::sp::X1)
        .child(ui::cells(&[
            (88.0, ui::pill("policy", p.warn).help("A rule, not a model: a person must approve")),
            (0.0, t("A person approves billing/", ui::body(), p.ink)),
            (120.0, t("Ana Lima", ui::small(), p.muted)),
        ]))
        .child(ui::cells(&[
            (88.0, ui::pill("blocking", p.bad).help("A finding that stops the merge until resolved")),
            (0.0, t("Refunds round up", ui::body(), p.ink)),
            (120.0, t("2 sources", ui::small(), p.muted)),
        ]))
        .child(ui::cells(&[
            (88.0, ui::pill("uncovered", p.warn).help("Changed lines no test ran")),
            (0.0, t("4 lines no test ran", ui::body(), p.ink)),
            (120.0, t("proration.rs", ui::small(), p.muted)),
        ]))
}

fn findings(s: &State, p: &Pal) -> El {
    col()
        .key("review-findings")
        .w_full()
        .gap(ui::sp::X3)
        .child(
            col()
                .key("finding-1")
                .w_full()
                .gap(ui::sp::X2)
                .child(
                    row()
                        .w_full()
                        .gap(ui::sp::X2)
                        .center_y()
                        .child(ui::pill("blocking", p.bad).help("A finding that stops the merge until resolved"))
                        .child(t("Refund rounding", ui::strong(), p.ink).shrink())
                        .child(ui::spacer())
                        .child(t("proration.rs:9", ui::small(), p.accent)),
                )
                .child(ui::agent_text("review-bot", "g-22", "The refund rounds up by up to one cent per line. Expected: down.", p))
                .child(ui::more(
                    s,
                    "finding-1-sources",
                    "2 more sources",
                    || {
                        col()
                            .w_full()
                            .gap(ui::sp::X2)
                            .child(ui::agent_text(
                                "lintwise",
                                "the northwind install (reported, not verified)",
                                "Possible off-by-one cent in refund_unused when used < whole.",
                                p,
                            ))
                            .child(ui::claim(
                                "Ana Lima · 10:26",
                                "Agree. Please round the refund down and add a test with 31 and 30 day periods.",
                                p,
                            ))
                    },
                    p,
                )),
        )
        .child(ui::more(
            s,
            "review-notes",
            "Notes · 1",
            || {
                col()
                    .key("finding-2")
                    .w_full()
                    .gap(ui::sp::X2)
                    .child(t("Overflow is unreachable under $92 billion", ui::body(), p.ink))
                    .child(ui::agent_text("review-bot", "g-22", "checked_mul cannot fail for realistic prices; keeping it is fine.", p))
            },
            p,
        ))
}

fn brief(p: &Pal) -> El {
    ui::facts(
        "self-review brief (no model)",
        &[
            ("Riskiest files", "proration.rs, refund.rs, ledger/post.rs".into()),
            ("Public API", "+ refund_unused, ~ prorate returns Result".into()),
            ("Dependencies", "Cargo.lock unchanged".into()),
            ("Workflows, settings", "none changed".into()),
            ("Tests", "4 added, 0 removed · 6 changed lines unrun".into()),
            ("Only reviewer", "not the pushing credential: review-bot is g-22".into()),
        ],
        p,
    )
}

fn diff_line(i: usize, p: Pal) -> El {
    let (sign, src) = DIFF[i % DIFF.len()];
    let block = i / DIFF.len();
    let uncovered = sign == '+' && (i % DIFF.len() == 8 || i % DIFF.len() == 9) && block == 0;
    let (mark, mc, help) = match sign {
        '+' if uncovered => ("○", p.bad, "uncovered: no test ran this line"),
        '+' if i % 5 == 2 => ("◆", p.ok, "covered, mutants killed: proration::rounds_down, proration::refund_31_30 (passed)"),
        '+' => ("●", p.ok, "covered: proration::whole_period (passed)"),
        _ => (" ", p.faint, ""),
    };
    let (fill, sc) = match sign {
        '+' => (p.ok.alpha(0.08), p.ok),
        '-' => (p.bad.alpha(0.08), p.bad),
        _ => (p.bg, p.faint),
    };
    row()
        .key(format!("diff-{i}"))
        .w_full()
        .h(20.0)
        .gap(8.0)
        .center_y()
        .fill(fill)
        .child(t(mark, ui::mono(), mc).w(14.0).help(help))
        .child(t(format!("{:>4}", 1 + i), ui::mono(), p.faint).w(40.0))
        .child(t(sign.to_string(), ui::mono(), sc).w(10.0))
        .child(t(src, ui::mono(), p.ink).grow(1.0))
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let dark = p.dark;
    let (needs, covered) = AT_SCOPE[s.scope.min(AT_SCOPE.len() - 1)];
    let scope_bar = row()
        .key("scope-bar")
        .w_full()
        .h(2.0)
        .fill(p.line)
        .child(el().h(2.0).fill(p.accent).grow((s.scope + 1) as f32))
        .child(el().h(2.0).grow((SCOPES.len() - 1 - s.scope.min(SCOPES.len() - 1)) as f32));
    let mechanical = ui::fold_line(
        "folded-mechanical",
        "Mechanical changes · 2".into(),
        "mek re-derived each exactly, so they need no reading.",
        s.is_open("folded-mechanical"),
        &p,
    );
    let mut left = col().w_full().h_full().gap(ui::sp::X3);
    if let Some(h) = ui::hint(s, "agents", "Tinted text is an agent's, with the grant it acted under.", &p) {
        left = left.child(h);
    }
    left = left.child(needs_you(&p)).child(mechanical);
    if s.is_open("folded-mechanical") {
        left = left
            .child(ui::cells(&[
                (24.0, t("≡", ui::body(), p.fact).help("verified: re-derived exactly")),
                (0.0, t("Renamed Plan::tier to Plan::level · 41 files", ui::body(), p.muted)),
                (90.0, t("verified", ui::small(), p.fact)),
            ]))
            .child(ui::cells(&[
                (24.0, t("≡", ui::body(), p.fact).help("verified: re-derived exactly")),
                (0.0, t("rustfmt · 6 files", ui::body(), p.muted)),
                (90.0, t("verified", ui::small(), p.fact)),
            ]));
    }
    let diff = ui::vlist(
        "diff-lines",
        DIFF_LINES,
        20.0,
        |_s: &State, i| format!("diff-{i}").into(),
        move |_s: &State, i| memo(format!("diff-line-{i}"), dark, move || diff_line(i, ui::pal(dark))),
    );
    let diff = ui::wide("diff", 640.0, col().w_full().h_full().child(diff)).grow(1.0).shrink().min_h(0.0);
    let left = left.child(diff);
    let right = col()
        .key("review-side")
        .w_full()
        .gap(ui::sp::X4)
        .child(findings(s, &p))
        .child(t("Ana Lima has billing/ open", ui::small(), p.muted))
        .child(ui::more(s, "review-brief", "Self-review brief", || brief(&p), &p))
        .child(ui::more(
            s,
            "review-checklist",
            "Checklist · 1 of 3",
            || {
                col()
                    .w_full()
                    .gap(ui::sp::X1)
                    .child(t("☑ Money math uses checked arithmetic", ui::body(), p.ink))
                    .child(t("☐ Refunds round toward the customer", ui::body(), p.ink))
                    .child(t("☐ A migration leaves the version before it working", ui::body(), p.ink))
            },
            &p,
        ));
    let lens_line = ui::more(
        s,
        "review-lens",
        &format!("Lens: {}", LENSES[s.lens.min(LENSES.len() - 1)]),
        || row().key("lenses-x").w_full().scroll_x().child(lenses(s, &p)),
        &p,
    );
    col()
        .key("review")
        .w_full()
        .h_full()
        .gap(ui::sp::X3)
        .child(
            ui::head(s, "Review", &format!("#{}", s.number), "review", &p)
                .help(format!("Approve covers exactly the scope shown · {covered}")),
        )
        .child(ui::ask(
            s,
            "review",
            None,
            || {
                col()
                    .w_full()
                    .h_full()
                    .gap(ui::sp::X3)
                    .child(t(needs, ui::small(), p.muted))
                    .child(breadcrumb(s, &p))
                    .child(scope_bar)
                    .child(lens_line)
                    .child(ui::split(s, "review-body", left, right, 400.0, 360.0, true, &p))
            },
            &p,
        ))
}

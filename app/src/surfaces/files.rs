//! A change's files (owner, 2026-12-18: one question first, files grouped by what they ask of
//! you, the diff in place). The question is whether the change can merge; under it, what mek knows
//! that answers it: the checks, who wrote the lines, the rule that asks for a person. The files
//! that need you come first, open, with the selected one's diff under it; the ones checks settled
//! and the generated ones wait behind a fold each. Each diff line says who wrote it and whether a
//! test ran it, in two thin marks beside its number.

use rune::{Color, Cx, El, Tx, col, el, row};

use crate::State;
use crate::surfaces::Surface;
use crate::ui::{self, Pal, sp, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "files", render }
}

/// What a file asks of you.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    /// A rule asks a person to approve it.
    NeedsYou,
    /// An agent wrote it and the checks cover it.
    Settled,
    /// A tool wrote it; its own rules checked it.
    Generated,
}

/// Who wrote a line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Who {
    Agent,
    Person,
    /// An unchanged line or a removed one: no mark.
    Before,
}

/// One line of a hunk: its number, `+`, `-` or ` `, its text, who wrote it, and whether a test ran it
/// on this push.
type Line = (u32, char, &'static str, Who, bool);

struct File {
    path: &'static str,
    add: u32,
    del: u32,
    group: Group,
    /// Why it is in its group, in a few words.
    why: &'static str,
    lines: &'static [Line],
    /// A note on it, by an agent under a grant.
    note: Option<(&'static str, &'static str, &'static str)>,
}

use Who::{Agent, Before, Person};

const FILES: &[File] = &[
    File {
        path: "src/billing/proration.rs",
        add: 42,
        del: 8,
        group: Group::NeedsYou,
        why: "1 blocking note",
        lines: &[
            (7, ' ', "pub fn prorate(used: u32, days: u32, whole_cents: i64) -> i64 {", Person, true),
            (8, '-', "    whole_cents * used as i64 / days as i64", Before, false),
            (8, '+', "    let cents = (used as i64 * whole_cents).div_ceil(days as i64);", Agent, true),
            (9, '+', "    debug_assert!(cents <= whole_cents);", Agent, true),
            (10, '+', "    cents", Agent, true),
            (11, ' ', "}", Before, false),
        ],
        note: Some(("review-bot", "g-22", "Blocking: the refund rounds up by up to one cent per line. Expected: down.")),
    },
    File {
        path: "src/billing/invoice.rs",
        add: 12,
        del: 3,
        group: Group::NeedsYou,
        why: "owner rule",
        lines: &[
            (31, ' ', "let line = Line::new(item, qty);", Before, false),
            (32, '+', "let line = line.prorated(period.used(), period.days());", Agent, true),
            (33, ' ', "total += line.cents();", Before, false),
        ],
        note: None,
    },
    File {
        path: "src/billing/refund.rs",
        add: 9,
        del: 2,
        group: Group::NeedsYou,
        why: "no test runs it yet",
        lines: &[
            (1, '+', "pub fn refund_unused(paid: i64, used: u32, days: u32) -> i64 {", Agent, false),
            (2, '+', "    paid - prorate(used, days, paid)", Agent, false),
            (3, '+', "}", Agent, false),
        ],
        note: None,
    },
    File {
        path: "src/api/invoices.rs",
        add: 6,
        del: 1,
        group: Group::Settled,
        why: "tests cover it",
        lines: &[
            (40, '-', "let entry = charge(&mut ledger, &inv)?;", Before, false),
            (40, '+', "let entry = charge_customer(&mut ledger, &inv)?;", Agent, true),
        ],
        note: None,
    },
    File {
        path: "tests/proration.rs",
        add: 64,
        del: 0,
        group: Group::Settled,
        why: "a test",
        lines: &[
            (1, '+', "#[test]", Agent, true),
            (2, '+', "fn a_zero_day_period_charges_nothing() {", Agent, true),
            (3, '+', "    assert_eq!(prorate(0, 30, 1_000), 0);", Agent, true),
            (4, '+', "}", Agent, true),
        ],
        note: None,
    },
    File {
        path: "docs/billing.md",
        add: 7,
        del: 2,
        group: Group::Settled,
        why: "prose",
        lines: &[(12, '+', "Proration counts whole days, both ends included.", Agent, false)],
        note: None,
    },
    File {
        path: "Cargo.lock",
        add: 4,
        del: 4,
        group: Group::Generated,
        why: "lock rules passed",
        lines: &[(210, '-', "version = \"1.4.1\"", Before, false), (210, '+', "version = \"1.4.2\"", Person, false)],
        note: None,
    },
];

fn owner(f: &File) -> &'static str {
    if f.path.starts_with("src/billing/") { "Ana Lima, you" } else { "anyone" }
}

const SETTLED: &str = "files-settled";
const GENERATED: &str = "files-generated";

/// Selects file `i`: its diff opens under it, in place. The detail beside it follows; a tablet's
/// sheet stays closed, since the diff is already in front of you.
fn pick(s: &mut State, i: usize, tx: &mut Tx) {
    s.sel[s.surface] = i;
    tx.instant();
}

fn file_row(i: usize, f: &File, selected: bool, p: &Pal) -> El {
    let mark = match f.group {
        Group::NeedsYou => p.warn,
        Group::Settled | Group::Generated => p.ok,
    };
    let cols = ui::cells(&[
        (16.0, ui::dot(mark)),
        (0.0, t(f.path, ui::mono(), p.ink)),
        (160.0, t(f.why, ui::small(), p.muted)),
        (40.0, t(format!("+{}", f.add), ui::small(), p.ok)),
        (40.0, t(format!("−{}", f.del), ui::small(), p.bad)),
    ]);
    row()
        .key(format!("file-{i}"))
        .test_id(ui::ROW_ID)
        .w_full()
        .px(sp::X2)
        .center_y()
        .role("button")
        .label(format!("{}, +{} −{}, {}", f.path, f.add, f.del, f.why))
        .help(if selected { "Its diff is open below" } else { "Opens its diff here" })
        .expanded(selected)
        .focusable(true)
        .radius(ui::RADIUS)
        .fill(if selected { p.sel } else { Color::TRANSPARENT })
        .hover(p.ink.alpha(0.04))
        .on_press(move |s: &mut State, tx: &mut Tx| pick(s, i, tx))
        .child(cols.grow(1.0).shrink())
}

/// A thin mark beside a line: who wrote it, or whether a test ran it.
fn bar(c: Color, help: &'static str) -> El {
    row().w(12.0).h(20.0).justify_center().center_y().help(help).child(row().w(3.0).h(16.0).radius(1.5).fill(c))
}

fn diff(i: usize, f: &File, p: &Pal) -> El {
    let mut c = col().key(format!("file-{i}-diff")).w_full().py(sp::X1).radius(ui::RADIUS).fill(p.raised).border(1.0, p.line);
    for (n, (num, sign, src, who, tested)) in f.lines.iter().enumerate() {
        let (fill, sc) = match sign {
            '+' => (p.ok.alpha(0.08), p.ok),
            '-' => (p.bad.alpha(0.08), p.bad),
            _ => (Color::TRANSPARENT, p.faint),
        };
        let (wc, wh) = match who {
            Agent => (p.agent, "an agent wrote this line"),
            Person => (p.muted, "a person wrote this line"),
            Before => (Color::TRANSPARENT, ""),
        };
        let (tc, th) = if *tested { (p.fact, "a test ran this line on this push") } else { (Color::TRANSPARENT, "") };
        c = c.child(
            row()
                .key(format!("file-{i}-line-{n}"))
                .w_full()
                .h(22.0)
                .gap(sp::X1)
                .center_y()
                .fill(fill)
                .child(t(format!("{num:>4}"), ui::mono(), p.faint).w(40.0))
                .child(bar(wc, wh))
                .child(bar(tc, th))
                .child(t(sign.to_string(), ui::mono(), sc).w(14.0))
                .child(t(*src, ui::mono(), p.ink).grow(1.0)),
        );
    }
    let legend = row()
        .key(format!("file-{i}-legend"))
        .w_full()
        .gap(sp::X4)
        .flex_wrap()
        .center_y()
        .child(row().gap(sp::X1).center_y().child(row().w(3.0).h(12.0).fill(p.agent)).child(t("an agent wrote it", ui::small(), p.muted)))
        .child(row().gap(sp::X1).center_y().child(row().w(3.0).h(12.0).fill(p.fact)).child(t("a test ran it", ui::small(), p.muted)))
        .child(t(format!("Owner: {}", owner(f)), ui::small(), p.muted));
    let mut open = col()
        .key(format!("file-{i}-open"))
        .w_full()
        .gap(sp::X2)
        .pl(sp::X6)
        .pb(sp::X2)
        .child(ui::wide(&format!("file-{i}-code"), 640.0, c))
        .child(legend);
    if let Some((agent, grant, note)) = f.note {
        open = open.child(ui::agent_text(agent, grant, note, p));
    }
    open
}

/// The file open now: the one chosen, unless its group is folded; then the first that needs you.
fn shown(s: &State) -> usize {
    let i = s.selected().min(FILES.len() - 1);
    let visible = match FILES[i].group {
        Group::NeedsYou => true,
        Group::Settled => s.is_open(SETTLED),
        Group::Generated => s.is_open(GENERATED),
    };
    if visible { i } else { FILES.iter().position(|f| f.group == Group::NeedsYou).unwrap_or(0) }
}

/// The rows of `group`, the open one with its diff under it.
fn group_rows(s: &State, group: Group, p: &Pal) -> El {
    let sel = shown(s);
    let name = match group {
        Group::NeedsYou => "Files that need you",
        Group::Settled => "Files checks settled",
        Group::Generated => "Generated files",
    };
    let mut c = col().key(format!("files-{}", group as u8)).role("group").label(name).w_full().gap(sp::X1);
    for (i, f) in FILES.iter().enumerate().filter(|(_, f)| f.group == group) {
        c = c.child(file_row(i, f, i == sel, p));
        if i == sel {
            c = c.child(diff(i, f, p));
        }
    }
    c
}

fn folded(s: &State, key: &'static str, group: Group, title: &str, why: &str, p: &Pal) -> El {
    let names: Vec<&str> = FILES.iter().filter(|f| f.group == group).map(|f| f.path).collect();
    let open = s.is_open(key);
    let line = format!("{title} · {}", names.join(", "));
    let head = ui::fold_line(key, line, why, open, p);
    if open { col().key(format!("{key}-group")).w_full().child(head).child(group_rows(s, group, p)) } else { head }
}

/// What answers the question: three facts, each with the word for its concept.
fn facts_line(p: &Pal) -> El {
    let fact = |key: &str, lead: &str, c: Color, rest: &str, help: &str| {
        row()
            .key(key.to_string())
            .gap(sp::X1)
            .center_y()
            .help(help.to_string())
            .child(t(lead, ui::strong(), c))
            .child(t(rest, ui::body(), p.muted).shrink())
    };
    row()
        .key("files-facts")
        .w_full()
        .gap(sp::X6)
        .flex_wrap()
        .center_y()
        .child(fact(
            "fact-checks",
            "Lint red,",
            p.bad,
            "5 checks reused",
            "Reused: the same inputs passed at 7c1e9a4, so mek answered from that run.",
        ))
        .child(fact(
            "fact-who",
            "312 lines",
            p.agent,
            "by waaagh-impl under g-17",
            "From the agent's signed edit records, checked against the push.",
        ))
        .child(
            fact(
                "fact-rule",
                "A person approves",
                p.warn,
                "src/billing/ ›",
                "The repository's rule billing-paths; you own billing. Opens the review.",
            )
            .role("link")
            .label("A person approves src/billing/: review it")
            .focusable(true)
            .radius(ui::RADIUS)
            .hover(p.ink.alpha(0.04))
            .on_press(|s: &mut State, tx: &mut Tx| {
                s.scope = 2;
                s.go_at(mek_ux::Scope::Change, "review", tx);
            }),
        )
}

/// Beside the list: the selected file's owner, rule and notes.
fn detail(s: &State, p: &Pal) -> El {
    let f = &FILES[shown(s)];
    let mut c = col().key("file-detail").w_full().gap(sp::X3).child(t(f.path, ui::strong(), p.ink));
    c = c.child(ui::facts(
        "this file",
        &[("Changed", format!("+{} −{}", f.add, f.del)), ("Why here", f.why.to_string()), ("Owner", owner(f).to_string())],
        p,
    ));
    c
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let needs = FILES.iter().filter(|f| f.group == Group::NeedsYou).count();
    let line = format!("Can #{} merge? Not yet: {needs} billing files need a person.", s.number());
    let body = col()
        .key("file-list")
        .w_full()
        .gap(sp::X3)
        .child(ui::section("files-needs", &format!("Needs you · {needs} files under the billing rule"), &p).child(group_rows(
            s,
            Group::NeedsYou,
            &p,
        )))
        .child(folded(s, SETTLED, Group::Settled, "Agent wrote, tests cover", "Checks settled these: nothing asks a person.", &p))
        .child(folded(s, GENERATED, Group::Generated, "Generated", "A tool wrote these; lock rules checked them.", &p))
        .child(el());
    col().key("files").w_full().h_full().gap(sp::X4).child(ui::head(s, "Files", &format!("#{}", s.number()), "files", &p)).child(ui::ask_q(
        s,
        "files",
        Some(crate::choices::waiting(&line)),
        Some(facts_line(&p)),
        || ui::split(s, "files-body", body, detail(s, &p), 380.0, 480.0, false, &p),
        &p,
    ))
}

//! Change: its state and what is left first; then the author's description, labeled as theirs;
//! then, in a style of its own, what mek computed. Then the stack around it, review, CI, history.

use rune::{Cx, El, col};

use crate::State;
use crate::activity::Status;
use crate::surfaces::Surface;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "change", render }
}

const STACK: &[(u32, &str, &str, Status)] = &[
    (415, "Rename Plan::tier to Plan::level", "waits on #412", Status::Idle),
    (412, "Prorate invoices on plan change", "needs Ana on billing/, lint red", Status::Blocked),
    (410, "Add Period::days with checked math", "landed 09:12", Status::Done),
];

const HISTORY: &[(&str, &str, &str)] = &[
    ("10:36", "patchset 3", "pushed by waaagh-impl under g-17 · fixes clippy::needless_borrow"),
    ("10:31", "lint red", "run 8815 · 5 jobs reused from 7c1e9a4"),
    ("10:20", "finding", "review-bot (g-22) and lintwise: rounding direction on refunds"),
    ("09:58", "patchset 2", "rebased on main; approvals on 41 unchanged hunks kept"),
    ("09:40", "opened", "by waaagh-impl for Sam Rivera under g-17, from issue #66"),
];

fn stack(s: &State, p: &Pal) -> El {
    let mut c = col().key("change-stack-rows").w_full().gap(ui::sp::X1);
    for (n, title, state, st) in STACK {
        let me = *n == s.number() || (*n == 412 && !STACK.iter().any(|x| x.0 == s.number()));
        c = c.child(
            ui::cells(&[
                (24.0, ui::status(*st, p)),
                (0.0, t(format!("#{n} {title}"), if me { ui::strong() } else { ui::body() }, p.ink)),
                (160.0, t(*state, ui::small(), p.muted)),
            ])
            .key(format!("stack-{n}")),
        );
    }
    c
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let description = ui::agent_text("waaagh-impl", "g-17", "Prorates invoices on a mid-period plan change. Closes #66.", &p);
    let computed = || {
        ui::facts(
            "from the commits, the policy and the provenance log",
            &[
                ("Components", "billing (14 files), ledger (3), tests (4)".into()),
                ("Policy matches", "billing-paths: 1 person (Ana Lima, claimed)".into()),
                ("Tests", "4 added, 0 removed · 6 changed lines no test ran".into()),
                ("Provenance", "312 lines proven agent (g-17) · 6 unaccounted".into()),
                ("Pushed by", "waaagh-impl under g-17 (verified credential)".into()),
                ("Reviewed by", "review-bot (g-22), lintwise (reported) · no person yet".into()),
                ("Cost", "$0.31 · reuse saved $0.58 · GitHub: $1.12".into()),
            ],
            &p,
        )
    };
    let history = || {
        let mut c = col().w_full().gap(ui::sp::X1);
        for (when, what, detail) in HISTORY {
            c = c.child(ui::cells(&[
                (52.0, t(*when, ui::small(), p.faint)),
                (0.0, t(*what, ui::body(), p.ink)),
                (0.0, t(*detail, ui::small(), p.muted)),
            ]));
        }
        c
    };
    let mut main = col().w_full().gap(ui::sp::X4);
    if let Some(h) = ui::hint(s, "stacks", "Changes in a stack land bottom-up through the queue.", &p) {
        main = main.child(h);
    }
    let main = main
        .child(
            col()
                .key("change-left")
                .w_full()
                .gap(ui::sp::X1)
                .child(ui::cells(&[(24.0, ui::status(Status::Blocked, &p)), (0.0, t("Review: billing/ waits on Ana", ui::body(), p.ink))]))
                .child(ui::cells(&[(24.0, ui::status(Status::Error, &p)), (0.0, t("Checks: lint red, agent fixing", ui::body(), p.ink))])),
        )
        .child(description)
        .child(ui::more(s, "change-stack", "Stack · 3", || stack(s, &p), &p));
    let side = col()
        .w_full()
        .gap(ui::sp::X3)
        .child(ui::kv("Covered", "41 of 44 hunks", &p))
        .child(ui::kv("Findings", "1 blocking, resolved", &p))
        .child(ui::more(s, "change-facts", "What mek computed", computed, &p))
        .child(ui::more(s, "change-history", "History · 5", history, &p));
    col()
        .key("change")
        .w_full()
        .h_full()
        .gap(ui::sp::X4)
        .child(ui::head(s, "Change", &format!("#{} Prorate invoices", s.number()), "change", &p))
        .child(ui::ask(s, "change", None, || ui::split(s, "change-body", main, side, 400.0, 520.0, false, &p), &p))
}

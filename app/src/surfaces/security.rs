//! Security: vulnerable dependencies, secrets and policy drift. A leaked secret always
//! interrupts; a vulnerability does when mek shows it is reachable. Everything else waits here,
//! grouped by the fix that clears it. A secret is never stored or shown.

use mek_ux::security::{Fix, Reach};
use rune::{Cx, El, col};

use crate::State;
use crate::activity::Status;
use crate::surfaces::Surface;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "security", render }
}

/// Each fix and the alerts it clears, those that interrupt first, then the most cleared
/// (`mek_ux::security::order`).
const BY_FIX: &[Fix] = &[
    Fix { what: "Upgrade fastparse-x 1.4.0 → 1.4.2", clears: 3, severity: "high", reach: Reach::From("src/ingest.rs:88") },
    Fix { what: "Remove dev-dependency mockhttp", clears: 4, severity: "medium", reach: Reach::DevOnly },
    Fix { what: "Upgrade chrono-lite 2.0.4 → 2.0.6", clears: 2, severity: "low", reach: Reach::Unknown },
    Fix { what: "Upgrade tinyurl-norm 0.9.1 → 0.9.3", clears: 1, severity: "medium", reach: Reach::Never },
];

const DRIFT: &[(&str, &str)] = &[
    ("Rule billing-paths removed", "in #415 by waaagh-impl (g-17): a change to the policy needs Ana Lima"),
    ("Workflow release.yml gained a secret", "DEPLOY_TOKEN, in #419: CI runs strangers' pull requests"),
];

fn secret(s: &State, p: &Pal) -> El {
    let found = || {
        ui::facts_el(
            "what erk found",
            vec![
                ("Where", ui::Fact::Words("config/deploy.env line 14, commit pushed by Sam Rivera".into())),
                ("Value", ui::Fact::Words("not stored, not shown".into())),
                ("Also in", ui::Fact::Words("CI log of run 8807: scrubbed before saving".into())),
                ("Do now", ui::Fact::Words("rotate the key, then dismiss with the rotation's date".into())),
                ("When", ui::Fact::At(ui::ago_min(30), "refused before it was stored".into())),
            ],
            p,
        )
    };
    col()
        .key("alert-secret")
        .w_full()
        .gap(ui::sp::X2)
        .child(ui::cells(&[
            (24.0, ui::status(Status::Blocked, p)),
            (0.0, t("Leaked cloud key", ui::strong(), p.ink)),
            (70.0, ui::pill("secret", p.bad)),
        ]))
        .child(ui::more(s, "secret-facts", "Where and what to do", found, p))
}

fn advisory(p: &Pal) -> El {
    col()
        .key("advisory")
        .w_full()
        .gap(ui::sp::X1)
        .child(ui::kv("Advisory", "MEK-2026-0004 · overflow in prorate for zero-day periods", p))
        .child(ui::kv("Private fork", "northwind/ledger-advisory-4 · CI on mek's machines, members only", p))
        .child(ui::kv("Fix", "#3 in the fork: green, approved by Ana Lima", p))
        .child(ui::kv("Publish", "merges the fix, posts the advisory, requests an identifier", p))
        .child(ui::untrusted(
            "the reporter",
            "A plan change with used = 0 days divides by zero in prorate. Steps: create a plan, change it the same second. I'd like credit as 'kestrel'.",
            p,
        ))
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let mut fixes = col().key("by-fix").w_full().gap(ui::sp::X1).child(ui::section("by-fix-head", "By the fix that clears it", &p));
    // Reachable ones need action; the rest fold.
    let open = s.is_open("fold-fixes");
    let fix_row = |i: usize, f: &Fix| {
        ui::cells(&[
            (24.0, ui::status(if f.interrupts() { Status::Blocked } else { Status::Idle }, &p)),
            (0.0, t(f.what, ui::body(), p.ink)),
            (290.0, t(f.line(), ui::small(), if f.interrupts() { p.bad } else { p.muted })),
            (70.0, if f.severity == "high" { ui::pill(f.severity, p.bad) } else { t(f.severity, ui::small(), p.faint) }),
        ])
        .key(format!("fix-{i}"))
    };
    let waits: Vec<_> = BY_FIX.iter().enumerate().filter(|(_, f)| !f.interrupts()).collect();
    for (i, f) in BY_FIX.iter().enumerate().filter(|(_, f)| f.interrupts()) {
        fixes = fixes.child(fix_row(i, f));
    }
    fixes = fixes.child(ui::fold_line(
        "fold-fixes",
        format!("Waiting · {}", waits.len()),
        "mek shows none of these reachable from code that ships.",
        open,
        &p,
    ));
    if open {
        for (i, f) in waits {
            fixes = fixes.child(fix_row(i, f));
        }
    }
    let drift = || {
        let mut c = col().key("drift").w_full().gap(ui::sp::X1);
        for (what, detail) in DRIFT {
            c = c.child(ui::cells(&[(24.0, ui::status(Status::Blocked, &p)), (0.0, t(*what, ui::body(), p.ink))]).help(detail.to_string()));
        }
        c
    };
    let delegated = ui::agent_text("waaagh-ops", "g-ops-3", "Opened #418 to upgrade fastparse-x. Waits for review.", &p);
    col().key("security").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Security", s.repo(), "security", &p)).child(ui::ask(
        s,
        "security",
        None,
        || {
            ui::split(
                s,
                "security-body",
                col().w_full().gap(ui::sp::X4).child(secret(s, &p)).child(fixes).child(delegated).child(ui::more(
                    s,
                    "security-drift",
                    "Policy drift · 2",
                    drift,
                    &p,
                )),
                col()
                    .w_full()
                    .gap(ui::sp::X3)
                    .child(ui::facts(
                        "reachability",
                        &[
                            ("How", "mek follows calls from your code to the vulnerable function".into()),
                            ("Reachable", "interrupts you".into()),
                            ("Not shown reachable", "waits here, grouped by the fix".into()),
                        ],
                        &p,
                    ))
                    .child(ui::more(s, "security-advisory", "Private advisory", || advisory(&p), &p)),
                420.0,
                520.0,
                false,
                &p,
            )
        },
        &p,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fixes_are_in_the_order_mek_lists_them() {
        let mut v = BY_FIX.to_vec();
        mek_ux::security::order(&mut v);
        assert_eq!(v, BY_FIX);
    }
}

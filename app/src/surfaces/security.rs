//! Security: vulnerable dependencies, secrets and policy drift. A leaked secret always
//! interrupts; a vulnerability does when mek shows it is reachable. Everything else waits here,
//! grouped by the fix that clears it. A secret is never stored or shown.

use rune::{Cx, El, col};

use crate::State;
use crate::activity::Status;
use crate::surfaces::Surface;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "security", render }
}

/// Fix, alerts it clears, severity, reachable.
const BY_FIX: &[(&str, &str, &str, &str)] = &[
    ("Upgrade fastparse-x 1.4.0 → 1.4.2", "3 alerts", "high", "reachable: Decoder::read_frame is called from src/ingest.rs:88"),
    ("Upgrade tinyurl-norm 0.9.1 → 0.9.3", "1 alert", "medium", "not reachable: url::normalize_host is never called"),
    ("Upgrade chrono-lite 2.0.4 → 2.0.6", "2 alerts", "low", "advisory names no function"),
    ("Remove dev-dependency mockhttp", "4 alerts", "medium", "dev-only: not in any shipped binary"),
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
    let mut fixes = col().key("by-fix").w_full().gap(ui::sp::X1);
    // Reachable ones need action; the rest fold, and say why on hover.
    let open = s.is_open("fold-fixes");
    let fix_row = |i: usize, fix: &str, n: &str, sev: &str, reach: &str| {
        ui::cells(&[
            (24.0, ui::status(if reach.starts_with("reachable") { Status::Blocked } else { Status::Idle }, &p)),
            (0.0, t(fix.to_string(), ui::body(), p.ink)),
            (70.0, if sev == "high" { ui::pill(sev.to_string(), p.bad) } else { t(sev.to_string(), ui::small(), p.faint) }),
        ])
        .help(format!("{n} · {reach}"))
        .key(format!("fix-{i}"))
    };
    let waits: Vec<_> = BY_FIX.iter().enumerate().filter(|(_, f)| !f.3.starts_with("reachable")).collect();
    for (i, (fix, n, sev, reach)) in BY_FIX.iter().enumerate().filter(|(_, f)| f.3.starts_with("reachable")) {
        fixes = fixes.child(fix_row(i, fix, n, sev, reach));
    }
    fixes = fixes.child(ui::fold_line(
        "fold-fixes",
        format!("Not reachable · {}", waits.len()),
        "Nothing that ships calls the vulnerable code.",
        open,
        &p,
    ));
    if open {
        for (i, (fix, n, sev, reach)) in waits {
            fixes = fixes.child(fix_row(i, fix, n, sev, reach));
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
                ui::more(s, "security-advisory", "Private advisory", || advisory(&p), &p),
                420.0,
                520.0,
                false,
                &p,
            )
        },
        &p,
    ))
}

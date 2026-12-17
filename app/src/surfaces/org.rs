//! An organization's overview: its one question, main's health per directory, and what needs
//! you there. Each directory and repository opens one level in.

use rune::{Cx, El, Tx, col, row};

use crate::State;
use crate::activity::Status;
use crate::surfaces::Surface;
use crate::surfaces::repos::main_of;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "org", render }
}

/// What needs you across the org, from the sample data: what, where, which surface, which change.
const NEEDS: &[(&str, &str, &str, u32)] = &[
    ("Approve 3 billing hunks in #412", "ledger", "review", 412),
    ("Rotate the leaked key", "ledger", "security", 0),
    ("Accept 2 outside reports", "ledger", "issues", 0),
    ("Answer a disputed finding on #88", "gateway", "review", 88),
];

/// Opens need `i` where it is decided.
fn open(s: &mut State, i: usize, tx: &mut Tx) {
    let Some(&(_, repo, chunk, n)) = NEEDS.get(i) else { return };
    s.repo = repo.into();
    if n > 0 {
        s.number = n;
        s.go_at(mek_ux::Scope::Change, chunk, tx);
    } else {
        s.go_at(mek_ux::Scope::Repo, chunk, tx);
    }
}

fn health_row(key: String, name: String, repos: &[&'static str], p: &Pal) -> El {
    let red = repos.iter().any(|r| main_of(r) != Status::Done);
    row()
        .key(key)
        .w_full()
        .h(ui::row_h(32.0))
        .gap(ui::sp::X3)
        .center_y()
        .child(ui::status(if red { Status::Error } else { Status::Done }, p))
        .child(t(name.clone(), ui::body(), p.ink).grow(1.0).shrink())
        .child(
            ui::sparkline(&ui::sample_trend(&name, 24), if red { p.bad } else { p.ok })
                .help(format!("main's health in {name}, last 24 runs")),
        )
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let o = s.org;
    let mut health = col().key("org-health").w_full().gap(ui::sp::X1).child(ui::section("org-health-head", "Main, by directory", &p));
    for d in o.dirs() {
        health = health.child(
            health_row(format!("org-dir-{d}"), format!("{d}/"), &o.repos_in(d), &p)
                .role("link")
                .focusable(true)
                .on_press(move |s: &mut State, tx: &mut Tx| s.go_dir(d, tx)),
        );
    }
    let loose: Vec<&'static str> = o.repos().into_iter().filter(|(ds, _)| ds.is_empty()).map(|(_, r)| r).collect();
    for r in loose {
        health = health.child(
            health_row(format!("org-repo-{r}"), r.to_string(), &[r], &p)
                .role("link")
                .focusable(true)
                .on_press(move |s: &mut State, tx: &mut Tx| s.go_repo(r, tx)),
        );
    }
    let items: Vec<El> = NEEDS
        .iter()
        .map(|(what, repo, ..)| ui::cells(&[(0.0, t(*what, ui::body(), p.ink)), (80.0, t(*repo, ui::small(), p.muted))]))
        .collect();
    let needs = col().w_full().gap(ui::sp::X2).child(ui::section("org-needs-head", "Needs you", &p)).child(ui::rows_to(
        s,
        "org-needs",
        "fold-org-needs",
        items,
        "Lower ranked.",
        Some(open),
        &p,
    ));
    let line = format!("{} things need you in {}.", NEEDS.len(), o.name);
    col().key("org").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Overview", o.name, "org", &p)).child(ui::ask_q(
        s,
        "org",
        Some(crate::choices::statement(&line, false)),
        None,
        || ui::split(s, "org-body", needs, health, 380.0, 480.0, false, &p),
        &p,
    ))
}

//! Changes: yours and your agents', everywhere (your scope) or in one repository. What needs you
//! leads; the selected change's state shows beside the list, and opening it goes to its tabs.

use mek_ux::Scope;
use rune::{Cx, El, Tx, col};

use crate::State;
use crate::activity::Status;
use crate::surfaces::Surface;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "changes", render }
}

/// Number, repository, title, who, state.
const CHANGES: &[(u32, &str, &str, &str, Status)] = &[
    (412, "ledger", "Prorate invoices on plan change", "waaagh-impl", Status::Blocked),
    (415, "ledger", "Drop rule billing-paths", "waaagh-impl", Status::Blocked),
    (418, "ledger", "Upgrade fastparse-x", "waaagh-ops", Status::Working),
    (77, "gateway", "Revert one hunk of #409", "waaagh-fix", Status::Working),
    (88, "gateway", "Retry budget per tenant", "Sam Rivera", Status::Idle),
    (31, "site", "Pricing page copy", "Lee Park", Status::Done),
    (414, "ledger", "Paginate invoice listing", "waaagh-impl", Status::Done),
];

fn mine(s: &State) -> Vec<&'static (u32, &'static str, &'static str, &'static str, Status)> {
    CHANGES.iter().filter(|c| s.level() != Scope::Repo || c.1 == s.repo()).collect()
}

fn detail(s: &State, c: &(u32, &'static str, &'static str, &'static str, Status), p: &Pal) -> El {
    col()
        .key("change-detail")
        .w_full()
        .gap(ui::sp::X3)
        .child(t(format!("#{} {}", c.0, c.2), ui::strong(), p.ink))
        .child(ui::status_word(c.4, p))
        .child(ui::kv("Repository", s.org.path(c.1), p))
        .child(ui::kv("By", c.3, p))
}

/// Opens change `i` of the list: its tabs, in its repository.
fn open(s: &mut State, i: usize, tx: &mut Tx) {
    let Some(&&(n, repo, ..)) = mine(s).get(i) else { return };
    s.repo = repo.into();
    s.go_change(n, tx);
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let list = mine(s);
    let needs = list.iter().filter(|c| c.4 == Status::Blocked).count();
    let line = match needs {
        0 => "No change waits on you.".to_string(),
        1 => "1 change waits on you.".to_string(),
        n => format!("{n} changes wait on you."),
    };
    let items: Vec<El> = list
        .iter()
        .map(|c| {
            ui::cells(&[
                (24.0, ui::status(c.4, &p)),
                (0.0, t(format!("#{} {}", c.0, c.2), ui::body(), p.ink)),
                (90.0, t(c.1, ui::small(), p.muted)),
            ])
            .help(format!("by {}", c.3))
        })
        .collect();
    let sel = s.selected().min(list.len().saturating_sub(1));
    let rows = ui::rows_to(s, "changes-list", "fold-changes", items, "Merged and quiet ones, by date.", Some(open), &p);
    let side = list.get(sel).map_or(col(), |c| detail(s, c, &p));
    col().key("changes").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Changes", "", "changes", &p)).child(ui::ask_q(
        s,
        "changes",
        Some(crate::choices::statement(&line, false)),
        None,
        || ui::split(s, "changes-body", rows, side, 380.0, 480.0, false, &p),
        &p,
    ))
}

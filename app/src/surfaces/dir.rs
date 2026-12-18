//! A directory's overview: its repositories with main's health, and the rules every repository
//! under it inherits.

use rune::{Cx, El, Tx, col};

use crate::State;
use crate::activity::Status;
use crate::surfaces::Surface;
use crate::surfaces::repos::main_of;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "dir", render }
}

fn rules(s: &State, p: &Pal) -> El {
    let mut c = col().key("dir-rules").w_full().gap(ui::sp::X1).child(ui::section("dir-rules-head", "Rules here", p));
    match s.org.dir(s.dir()) {
        Some(d) if !d.rules.is_empty() => {
            for (k, v) in d.rules {
                c = c.child(ui::kv(k, *v, p).help(format!("Every repository under {}/ inherits it", d.name)));
            }
        }
        _ => c = c.child(t("None: the org's rules apply.", ui::small(), p.muted)),
    }
    c
}

/// Opens repository `i` of this directory on its overview.
fn open(s: &mut State, i: usize, tx: &mut Tx) {
    if let Some(r) = s.org.repos_in(s.dir()).get(i).copied() {
        s.go_repo(r, tx);
    }
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let repos = s.org.repos_in(s.dir());
    let red: Vec<_> = repos.iter().filter(|r| main_of(r) != Status::Done).collect();
    let line = match red.first() {
        Some(r) => format!("{r}'s main is red."),
        None => format!("{}/ is green.", s.dir()),
    };
    let items: Vec<El> = repos.iter().map(|r| ui::cells(&[(24.0, ui::status(main_of(r), &p)), (0.0, t(*r, ui::body(), p.ink))])).collect();
    let main =
        col().w_full().gap(ui::sp::X3).child(ui::rows_to(s, "dir-repos", "fold-dir-repos", items, "Green repositories.", Some(open), &p));
    col().key("dir").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Overview", &format!("{}/", s.dir()), "dir", &p)).child(ui::ask_q(
        s,
        "dir",
        Some(crate::choices::statement(&line, !red.is_empty())),
        None,
        || ui::split(s, "dir-body", main, rules(s, &p), 380.0, 480.0, false, &p),
        &p,
    ))
}

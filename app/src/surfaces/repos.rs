//! Repositories: yours (your scope, with saved views), an organization's (grouped by directory,
//! unless you chose search only), or one directory's. Opening one goes to its overview.

use mek_ux::Scope;
use rune::{Cx, El, Tx, col, row};

use crate::activity::Status;
use crate::surfaces::Surface;
use crate::ui::{self, Pal, t};
use crate::{RepoNav, State};

pub(crate) fn module() -> Surface {
    Surface { chunk: "repos", render }
}

/// A repository's main: red or green, from the sample data.
pub(crate) fn main_of(repo: &str) -> Status {
    if repo == "ledger" { Status::Error } else { Status::Done }
}

/// The saved views at your scope.
const VIEWS: &[&str] = &["Yours", "Needs you", "All"];

fn listed(s: &State) -> Vec<&'static str> {
    let all: Vec<&'static str> = match s.level {
        Scope::Dir => s.org.repos_in(&s.dir),
        _ => s.org.repos().into_iter().map(|(_, r)| r).collect(),
    };
    if s.level != Scope::You {
        return all;
    }
    match s.repo_view {
        0 => all.into_iter().filter(|r| s.recent.iter().any(|x| x == r)).collect(),
        1 => all.into_iter().filter(|r| main_of(r) != Status::Done).collect(),
        _ => all,
    }
}

fn detail(s: &State, repo: &'static str, p: &Pal) -> El {
    let mut c = col()
        .key("repo-detail")
        .w_full()
        .gap(ui::sp::X3)
        .child(t(s.org.path(repo), ui::strong(), p.ink))
        .child(ui::status_word(main_of(repo), p))
        .child(
            ui::sparkline(&ui::sample_trend(repo, 24), if main_of(repo) == Status::Done { p.ok } else { p.bad })
                .help("main's health, last 24 runs"),
        );
    for key in crate::org::KEYS.iter().take(3) {
        if let Some((v, from)) = s.org.resolve(repo, key) {
            c = c.child(ui::kv(key, format!("{v} · {}", from.label()), p));
        }
    }
    c
}

/// Opens repository `i` of the list on its overview.
fn open(s: &mut State, i: usize, tx: &mut Tx) {
    if let Some(r) = listed(s).get(i).copied() {
        s.go_repo(r, tx);
    }
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let list = listed(s);
    let red = list.iter().filter(|r| main_of(r) != Status::Done).count();
    let line = match red {
        0 => format!("{} repositories, all green.", list.len()),
        1 => format!("{} repositories; 1 has a red main.", list.len()),
        n => format!("{} repositories; {n} have a red main.", list.len()),
    };
    let grouped = s.level == Scope::Org && s.org.has_dirs() && s.repo_nav == RepoNav::ByDirectory;
    let items: Vec<El> = list
        .iter()
        .map(|r| {
            let dirs = s.org.dirs_of(r).unwrap_or_default();
            let where_ = if grouped && !dirs.is_empty() {
                format!("{}/", dirs.iter().map(|d| d.name).collect::<Vec<_>>().join("/"))
            } else {
                String::new()
            };
            ui::cells(&[(24.0, ui::status(main_of(r), &p)), (0.0, t(*r, ui::body(), p.ink)), (100.0, t(where_, ui::small(), p.muted))])
        })
        .collect();
    let sel = s.selected().min(list.len().saturating_sub(1));
    let mut main = col().w_full().gap(ui::sp::X3);
    if s.level == Scope::You {
        let mut views = row().key("repo-views").role("tablist").w_full().gap(ui::sp::X2);
        for (i, v) in VIEWS.iter().enumerate() {
            let on = s.repo_view == i;
            views = views.child(
                ui::btn(format!("repo-view-{i}"), v, ui::Btn::Secondary, &p)
                    .role("tab")
                    .a11y_selected(on)
                    .fill(if on { p.sel } else { rune::Color::TRANSPARENT })
                    .on_press(move |s: &mut State| {
                        s.repo_view = i;
                        s.select(0);
                        s.detail_open = false;
                    }),
            );
        }
        main = main.child(views);
    }
    if grouped {
        for d in s.org.dirs() {
            main = main.child(
                row()
                    .key(format!("dir-link-{d}"))
                    .role("link")
                    .label(format!("{d}/"))
                    .focusable(true)
                    .h(ui::hit(28.0))
                    .center_y()
                    .on_press(move |s: &mut State, tx: &mut Tx| s.go_dir(d, tx))
                    .child(t(format!("{d}/ · {}", s.org.repos_in(d).len()), ui::label(), p.accent)),
            );
        }
    }
    main = main.child(ui::rows_to(s, "repo-list", "fold-repos", items, "Quiet repositories, by name.", Some(open), &p));
    let side = list.get(sel).map_or(col(), |r| detail(s, r, &p));
    let context = if s.level == Scope::Dir { format!("{}/", s.dir) } else { String::new() };
    col().key("repos").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Repositories", &context, "repos", &p)).child(ui::ask_q(
        s,
        "repos",
        Some(crate::choices::statement(&line, red > 0)),
        None,
        || ui::split(s, "repos-body", main, side, 380.0, 480.0, false, &p),
        &p,
    ))
}

//! Repositories: yours (your scope, with saved views), an organization's (grouped by directory,
//! unless you chose search only), or one directory's. Opening one goes to its overview.

use mek_ux::Scope;
use mek_ux::repo::Health;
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

/// A repository's health, from the sample data: who is on a red main, what waits on you there,
/// its agents at work and what it spent today.
pub(crate) fn health(repo: &str) -> Health {
    let red = main_of(repo) != Status::Done;
    let (on_it, waits_on_you, agents, spend_cents) = match repo {
        "ledger" => (Some("waaagh-ops"), 2, 2, 210),
        "gateway" => (None, 0, 1, 140),
        "site" => (None, 0, 0, 10),
        "infra" => (None, 0, 1, 30),
        _ => (None, 0, 0, 0),
    };
    Health { red, on_it, waits_on_you, agents, spend_cents }
}

/// The saved views at your scope.
const VIEWS: &[&str] = &["Yours", "Needs you", "All"];

fn listed(s: &State) -> Vec<&'static str> {
    let all: Vec<&'static str> = match s.level() {
        Scope::Dir => s.org.repos_in(s.dir()),
        _ => s.org.repos().into_iter().map(|(_, r)| r).collect(),
    };
    let mut list: Vec<&'static str> = if s.level() != Scope::You {
        all
    } else {
        match s.repo_view() {
            0 => all.into_iter().filter(|r| s.recent.iter().any(|x| x == r)).collect(),
            1 => all
                .into_iter()
                .filter(|r| {
                    let h = health(r);
                    h.red || h.waits_on_you > 0
                })
                .collect(),
            _ => all,
        }
    };
    // What is wrong first, then what waits on you, then where agents work; the quiet ones last.
    // Grouped by directory, that order holds within each directory, and the directories keep theirs.
    list.sort_by(|a, b| health(a).rank(&health(b)));
    if grouped(s) {
        let order: Vec<&str> = s.org.repos().into_iter().map(|(ds, _)| ds.first().map_or("", |d| d.name)).collect();
        let at = |r: &str| {
            let dir = s.org.dirs_of(r).and_then(|ds| ds.first().map(|d| d.name)).unwrap_or("");
            order.iter().position(|d| *d == dir).unwrap_or(usize::MAX)
        };
        list.sort_by_key(|r| at(r));
    }
    list
}

/// Whether the organization's list is grouped by directory.
fn grouped(s: &State) -> bool {
    s.level() == Scope::Org && s.org.has_dirs() && s.repo_nav == RepoNav::ByDirectory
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
    let h = health(repo);
    c = c.child(ui::para(h.line(), p.ink)).child(ui::kv("Spent", h.spend(), p));
    // Its rules in words; the setting's name and where it is set are on Settings.
    for key in crate::org::KEYS.iter().take(3) {
        if let Some((v, from)) = s.org.resolve(repo, key) {
            c = c.child(ui::kv(crate::org::plain(key), format!("{v} · {}", from.label()), p).help(*key));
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
    let line = match (red, list.first().map(|r| (*r, health(r)))) {
        (0, _) => format!("{} repositories, all green.", list.len()),
        (1, Some((r, h))) => match h.on_it {
            Some(who) => format!("{r}'s main is red; {who} is on it."),
            None => format!("{r}'s main is red, and nobody is on it."),
        },
        (n, _) => format!("{} repositories; {n} have a red main.", list.len()),
    };
    let grouped = grouped(s);
    let items: Vec<El> = list
        .iter()
        .map(|r| {
            let dirs = s.org.dirs_of(r).unwrap_or_default();
            let where_ = if grouped && !dirs.is_empty() {
                format!("{}/", dirs.iter().map(|d| d.name).collect::<Vec<_>>().join("/"))
            } else {
                String::new()
            };
            let h = health(r);
            let trend = if ui::phone() {
                rune::el()
            } else {
                ui::sparkline(&ui::sample_trend(r, 16), if h.red { p.bad } else { p.ok }).help("main's last 16 runs")
            };
            row()
                .w_full()
                .min_h(ui::hit(44.0))
                .py(ui::sp::X1)
                .gap(ui::sp::X3)
                .center_y()
                .child(row().w(16.0).justify_center().child(ui::status(main_of(r), &p)))
                .child(col().grow(1.0).shrink().min_w(0.0).child(t(format!("{where_}{r}"), ui::body(), p.ink)).child(t(
                    h.line(),
                    ui::small(),
                    if h.red { p.bad } else { p.muted },
                )))
                .child(trend)
        })
        .collect();
    let sel = s.selected().min(list.len().saturating_sub(1));
    let mut main = col().w_full().gap(ui::sp::X3);
    if s.level() == Scope::You {
        // The saved views are a choice in the content, not a second row of tabs.
        main = main.child(ui::pick_one(
            s,
            "repo-views",
            "Showing",
            VIEWS,
            s.repo_view(),
            |s, i| {
                s.repo_view = i;
                s.select(0);
                s.detail_open = false;
            },
            &p,
        ));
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
    main = main.child(ui::rows_to(
        s,
        "repo-list",
        "fold-repos",
        items,
        "Ranked below the ones above: what is wrong first, the quiet ones last.",
        Some(open),
        &p,
    ));
    let side = list.get(sel).map_or(col(), |r| detail(s, r, &p));
    let context = if s.level() == Scope::Dir { format!("{}/", s.dir()) } else { String::new() };
    col().key("repos").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Repositories", &context, "repos", &p)).child(ui::ask_q(
        s,
        "repos",
        Some(crate::choices::statement(&line, red > 0)),
        None,
        || ui::split(s, "repos-body", main, side, 380.0, 480.0, false, &p),
        &p,
    ))
}

//! A directory's overview says what it sets and what it inherits (owner, 2026-12-18, from the
//! organization pages canvas): the question is main's health and the first rule it sets; then its
//! repositories with main's health, what it sets itself (and what that replaces), and what it
//! inherits from above, each in words (`mek_ux::rules`). Beside: who works here.

use mek_ux::rules::{self, Line};
use rune::{Cx, El, Tx, col, row};

use crate::Scope;
use crate::State;
use crate::activity::Status;
use crate::org::{From, KEYS, Org};
use crate::surfaces::Surface;
use crate::surfaces::agents::AGENTS;
use crate::surfaces::repos::{health, main_of};
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "dir", render }
}

/// What applies just above directory `name`: each setting's value and where it was set ("northwind",
/// "payments/"), from the org down to its parent directory.
fn above(o: &'static Org, name: &str) -> Vec<(&'static str, &'static str, String)> {
    let chain = o.repos().into_iter().find(|(ds, _)| ds.iter().any(|d| d.name == name)).map(|(ds, _)| ds).unwrap_or_default();
    let parent = chain.iter().take_while(|d| d.name != name).last().map(|d| d.name);
    KEYS.iter()
        .filter_map(|k| {
            let got = match parent {
                Some(p) => o.resolve_dir(p, k),
                None => o.rules.iter().find(|(rk, _)| rk == k).map(|(_, v)| (*v, From::Org)),
            };
            got.map(|(v, from)| (*k, v, if from == From::Org { o.name.to_string() } else { from.label() }))
        })
        .collect()
}

/// The two lists: what this directory sets, then what it inherits.
fn lines(s: &State) -> (Vec<Line>, Vec<Line>) {
    let own = s.org.dir(s.dir()).map_or(&[][..], |d| d.rules);
    let up = above(s.org, s.dir());
    let up: Vec<(&str, &str, &str)> = up.iter().map(|(k, v, f)| (*k, *v, f.as_str())).collect();
    rules::here_and_above(own, &up)
}

/// Opens repository `i` of this directory on its overview.
fn open(s: &mut State, i: usize, tx: &mut Tx) {
    if let Some(r) = s.org.repos_in(s.dir()).get(i).copied() {
        s.go_repo(r, tx);
    }
}

/// A rule set here opens this directory's settings.
fn open_set(s: &mut State, _: usize, tx: &mut Tx) {
    s.go_at(Scope::Dir, "settings", tx);
}

/// An inherited rule opens the settings where it is set: the parent directory's, or the org's.
fn open_inherited(s: &mut State, i: usize, tx: &mut Tx) {
    let (_, inherited) = lines(s);
    let Some(l) = inherited.get(i) else { return };
    let from = l.note.trim_start_matches("from ").trim_end_matches('/').to_string();
    if s.org.dir(&from).is_some() {
        s.dir = from;
        s.go_at(Scope::Dir, "settings", tx);
    } else {
        s.go_at(Scope::Org, "settings", tx);
    }
}

fn rule_rows(ls: &[Line], p: &Pal) -> Vec<El> {
    ls.iter()
        .map(|l| {
            row().w_full().center_y().child(col().grow(1.0).shrink().gap(2.0).child(t(l.words.clone(), ui::body(), p.ink)).child(t(
                l.note.clone(),
                ui::small(),
                p.muted,
            )))
        })
        .collect()
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let dir = s.dir();
    let repos = s.org.repos_in(dir);
    let red = repos.iter().find(|r| main_of(r) != Status::Done).copied();
    let own = s.org.dir(dir).map_or(&[][..], |d| d.rules);
    let line = rules::dir_line(dir, red, own);
    let items: Vec<El> = repos
        .iter()
        .map(|r| {
            // A phone shows the name; how it is doing is a step away, on the repository.
            let mut words = col().grow(1.0).shrink().gap(2.0).child(t(*r, ui::body(), p.ink));
            if !ui::phone() {
                words = words.child(t(health(r).line(), ui::small(), p.muted).wrap());
            }
            row().w_full().gap(ui::sp::X3).center_y().child(ui::status(main_of(r), &p)).child(words)
        })
        .collect();
    let (set, inherited) = lines(s);
    let from = inherited.first().map_or_else(|| s.org.name.to_string(), |l| l.note.trim_start_matches("from ").to_string());
    let mut main = col()
        .w_full()
        .gap(ui::sp::X4)
        .child(ui::section("dir-repos-head", "Repositories", &p))
        .child(ui::rows_to(s, "dir-repos", "fold-dir-repos", items, "Green repositories.", Some(open), &p))
        .child(ui::section("dir-sets-head", &format!("What {dir}/ sets"), &p));
    main = if set.is_empty() {
        main.child(t(format!("Nothing: {from}'s rules apply."), ui::small(), p.muted))
    } else {
        main.child(ui::rows_to(s, "dir-sets", "fold-dir-sets", rule_rows(&set, &p), "More it sets.", Some(open_set), &p))
    };
    main = main.child(ui::section("dir-inherits-head", &format!("What it inherits from {from}"), &p)).child(ui::rows_to(
        s,
        "dir-inherits",
        "fold-dir-inherits",
        rule_rows(&inherited, &p),
        "More inherited rules.",
        Some(open_inherited),
        &p,
    ));
    let agents: Vec<&str> = AGENTS.iter().filter(|a| a.repos.iter().any(|r| repos.contains(r))).map(|a| a.name).collect();
    let side = ui::facts(
        "who works here",
        &[
            ("Repositories", repos.join(", ")),
            ("Agents", if agents.is_empty() { "none".to_string() } else { agents.join(", ") }),
            ("Main", red.map_or_else(|| "green in all".to_string(), |r| format!("red in {r}"))),
        ],
        &p,
    );
    col().key("dir").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Overview", &format!("{dir}/"), "dir", &p)).child(ui::ask_q(
        s,
        "dir",
        Some(crate::choices::statement(&line, red.is_some())),
        None,
        || ui::split(s, "dir-body", main, side, 380.0, 480.0, false, &p),
        &p,
    ))
}

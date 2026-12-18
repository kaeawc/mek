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

/// What applies just above directory `name`, setting by setting: its value, where it was set as a
/// person reads it ("northwind", "payments/"), and as data. From the org down to its parent.
fn above(o: &'static Org, name: &str) -> Vec<(&'static str, &'static str, String, From)> {
    let chain = o.chain(name);
    let parent = chain.len().checked_sub(2).and_then(|i| chain.get(i)).map(|d| d.name);
    KEYS.iter()
        .filter_map(|k| {
            let got = match parent {
                Some(p) => o.resolve_dir(p, k),
                None => o.rules.iter().find(|(rk, _)| rk == k).map(|(_, v)| (*v, From::Org)),
            };
            got.map(|(v, from)| (*k, v, if from == From::Org { o.name.to_string() } else { from.label() }, from))
        })
        .collect()
}

/// What this directory sets, what it inherits, and where each inherited rule was set.
fn lines(s: &State) -> (Vec<Line>, Vec<Line>, Vec<From>) {
    let own = s.org.dir(s.dir()).map_or(&[][..], |d| d.rules);
    let up = above(s.org, s.dir());
    let froms = up.iter().filter(|(k, ..)| !own.iter().any(|(ok, _)| ok == k)).map(|(.., f)| f.clone()).collect();
    let up: Vec<(&str, &str, &str)> = up.iter().map(|(k, v, f, _)| (*k, *v, f.as_str())).collect();
    let (set, inherited) = rules::here_and_above(own, &up);
    (set, inherited, froms)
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

/// An inherited rule opens the settings where it is set: the directory's, or the org's.
fn open_inherited(s: &mut State, i: usize, tx: &mut Tx) {
    let (_, _, froms) = lines(s);
    match froms.get(i) {
        Some(From::Dir(path)) => {
            s.dir = path.rsplit('/').next().unwrap_or(path).to_string();
            s.go_at(Scope::Dir, "settings", tx);
        }
        Some(_) => s.go_at(Scope::Org, "settings", tx),
        None => {}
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
    let (set, inherited, _) = lines(s);
    // Where the inherited rules come from: one source by name, several as "above".
    let mut sources: Vec<&str> = Vec::new();
    for l in &inherited {
        let f = l.note.trim_start_matches("from ");
        if !sources.contains(&f) {
            sources.push(f);
        }
    }
    let from = match sources.as_slice() {
        [] => s.org.name.to_string(),
        [one] => (*one).to_string(),
        _ => "above".to_string(),
    };
    let mut main = col().w_full().gap(ui::sp::X4).child(ui::section("dir-repos-head", "Repositories", &p));
    main = if repos.is_empty() {
        main.child(t("No repositories yet.", ui::small(), p.muted))
    } else {
        main.child(ui::rows_to(s, "dir-repos", "fold-dir-repos", items, "Green repositories.", Some(open), &p))
    };
    main = main.child(ui::section("dir-sets-head", &format!("What {dir}/ sets"), &p));
    main = if set.is_empty() {
        main.child(t("Nothing: the rules above apply.", ui::small(), p.muted))
    } else {
        main.child(ui::rows_to(s, "dir-sets", "fold-dir-sets", rule_rows(&set, &p), "More it sets.", Some(open_set), &p))
    };
    main = main.child(ui::section("dir-inherits-head", &format!("What it inherits from {from}"), &p));
    main = if inherited.is_empty() {
        main.child(t("Nothing: it sets every rule itself.", ui::small(), p.muted))
    } else {
        main.child(ui::rows_to(
            s,
            "dir-inherits",
            "fold-dir-inherits",
            rule_rows(&inherited, &p),
            "More inherited rules.",
            Some(open_inherited),
            &p,
        ))
    };
    let agents: Vec<&str> = AGENTS.iter().filter(|a| a.repos.iter().any(|r| repos.contains(r))).map(|a| a.name).collect();
    let side = ui::facts(
        "who works here",
        &[
            ("Agents", if agents.is_empty() { "none".to_string() } else { agents.join(", ") }),
            (
                "Main",
                red.map_or_else(
                    || "green in all".to_string(),
                    |r| match health(r).on_it {
                        Some(who) => format!("red in {r}; {who} is on it"),
                        None => format!("red in {r}; nobody is on it"),
                    },
                ),
            ),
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

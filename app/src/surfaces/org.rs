//! An organization's overview: what needs you there, ranked by what each answer unblocks, then the
//! org as a tree (org > directory > repository), each level tagged with what it sets in words and
//! each repository with main's health. Every row opens where it is decided or one level in.

use mek_ux::inbox::Unblocks;
use mek_ux::rules;
use rune::{Cx, El, Tx, col, row};

use crate::State;
use crate::activity::Status;
use crate::org::Node;
use crate::surfaces::Surface;
use crate::surfaces::repos::health;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "org", render }
}

/// One thing that needs you in the org, from the sample data.
struct Need {
    what: &'static str,
    repo: &'static str,
    /// The surface it is decided on.
    chunk: &'static str,
    /// The change it is on, if any.
    number: Option<u32>,
    unblocks: Unblocks,
    /// Why it matters when nothing waits on it.
    why: &'static str,
}

const NEEDS: &[Need] = &[
    Need {
        what: "Approve 3 billing hunks in #412",
        repo: "ledger",
        chunk: "review",
        number: Some(412),
        unblocks: Unblocks::new(0, 1, 0),
        why: "",
    },
    Need {
        what: "Rotate the leaked key",
        repo: "ledger",
        chunk: "security",
        number: None,
        unblocks: Unblocks::new(0, 0, 0),
        why: "found 2 h ago",
    },
    Need {
        what: "Answer waaagh-impl on #412: refunds up or to the cent?",
        repo: "ledger",
        chunk: "change",
        number: Some(412),
        unblocks: Unblocks::new(1, 2, 0),
        why: "",
    },
    Need { what: "Accept 2 outside reports", repo: "ledger", chunk: "issues", number: None, unblocks: Unblocks::new(0, 0, 2), why: "" },
    Need {
        what: "Answer a disputed finding on #88",
        repo: "gateway",
        chunk: "review",
        number: Some(88),
        unblocks: Unblocks::new(0, 1, 0),
        why: "",
    },
];

/// What needs you, by what each unblocks: agents, then merges, then people.
fn needs() -> Vec<&'static Need> {
    let mut v: Vec<&Need> = NEEDS.iter().collect();
    v.sort_by(|a, b| a.unblocks.rank(&b.unblocks));
    v
}

/// Opens need `i` where it is decided.
fn open(s: &mut State, i: usize, tx: &mut Tx) {
    if let Some(n) = needs().get(i) {
        s.go_in(Some(n.repo), n.number, n.chunk, tx);
    }
}

/// One level of the tree: its dot, name, a line under it and the tag of what it sets.
fn level(key: String, depth: f32, red: bool, name: String, line: String, tag: String, p: &Pal) -> El {
    let mut words = col().grow(1.0).shrink().gap(2.0).child(t(name, ui::body(), p.ink));
    if !line.is_empty() {
        words = words.child(t(line, ui::small(), p.muted));
    }
    let mut r = row()
        .key(key)
        .w_full()
        .min_h(ui::row_h(40.0))
        .pl(ui::sp::X2 + depth * 20.0)
        .pr(ui::sp::X2)
        .gap(ui::sp::X3)
        .center_y()
        .radius(ui::RADIUS)
        .child(ui::status(if red { Status::Error } else { Status::Done }, p))
        .child(words);
    if !tag.is_empty() {
        r = r.child(t(tag.clone(), ui::small(), p.muted).shrink().help(format!("Set here: {tag}")));
    }
    r
}

/// The org as a tree: the org's own rules, each directory with what it sets and its repositories,
/// then the repositories in no directory.
fn tree(s: &State, p: &Pal) -> El {
    let o = s.org;
    let red_in = |repos: &[&str]| repos.iter().any(|r| health(r).red);
    let all: Vec<&'static str> = o.repos().into_iter().map(|(_, r)| r).collect();
    let mut c = col().key("org-tree").w_full().gap(ui::sp::X1).child(ui::section("org-tree-head", &format!("How {} is set up", o.name), p));
    c = c.child(level("org-root".into(), 0.0, red_in(&all), o.name.to_string(), String::new(), rules::sets(o.rules, 2), p));
    let repo_row = |r: &'static str, depth: f32| {
        let own: Vec<(&str, &str)> = o.repo_rules.iter().filter(|(x, ..)| *x == r).map(|(_, k, v)| (*k, *v)).collect();
        level(format!("org-repo-{r}"), depth, health(r).red, r.to_string(), health(r).line(), rules::sets(&own, 2), p)
            .role("link")
            .focusable(true)
            .on_press(move |s: &mut State, tx: &mut Tx| s.go_repo(r, tx))
    };
    for n in o.children {
        match n {
            Node::Dir(d) => {
                let repos = o.repos_in(d.name);
                let count = match repos.len() {
                    1 => "1 repository".to_string(),
                    k => format!("{k} repositories"),
                };
                let name = d.name;
                c = c.child(
                    level(format!("org-dir-{name}"), 1.0, red_in(&repos), format!("{name}/"), count, rules::sets(d.rules, 2), p)
                        .role("link")
                        .focusable(true)
                        .on_press(move |s: &mut State, tx: &mut Tx| s.go_dir(name, tx)),
                );
                for r in repos {
                    c = c.child(repo_row(r, 2.0));
                }
            }
            Node::Repo(r) => c = c.child(repo_row(r, 1.0)),
        }
    }
    c
}

/// The month in numbers mek computed, and what the tree means the first time.
fn side(s: &State, p: &Pal) -> El {
    let all: Vec<&'static str> = s.org.repos().into_iter().map(|(_, r)| r).collect();
    let green = all.iter().filter(|r| !health(r).red).count();
    let mut c = col().w_full().gap(ui::sp::X3).child(ui::facts(
        "this month",
        &[
            ("Spend", "$14.82 of $25.00".into()),
            ("Reuse answered", "1,212 jobs".into()),
            ("Reuse saved", "$9.66".into()),
            ("Main green", format!("{green} of {} repositories", all.len())),
        ],
        p,
    ));
    if let Some(h) = ui::hint(
        s,
        "org",
        "An org holds directories, and a directory holds repositories. What a level sets, everything under it inherits unless it sets its own.",
        p,
    ) {
        c = c.child(h);
    }
    c
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let o = s.org;
    let list = needs();
    let items: Vec<El> = list
        .iter()
        .map(|n| {
            let line = if n.why.is_empty() { n.unblocks.line() } else { n.why.to_string() };
            col().w_full().gap(2.0).child(t(n.what, ui::body(), p.ink)).child(t(format!("{} · {line}", n.repo), ui::small(), p.muted))
        })
        .collect();
    let main =
        col()
            .w_full()
            .gap(ui::sp::X4)
            .child(
                col()
                    .w_full()
                    .gap(ui::sp::X1)
                    .child(ui::section("org-needs-head", "Needs you, by what each unblocks", &p))
                    .child(ui::rows_to(s, "org-needs", "fold-org-needs", items, "What unblocks less.", Some(open), &p)),
            )
            .child(tree(s, &p));
    let all: Vec<&'static str> = o.repos().into_iter().map(|(_, r)| r).collect();
    let red: Vec<&str> = all.iter().copied().filter(|r| health(r).red).collect();
    let need = format!("{} need you.", NEEDS.len());
    let line = match red.as_slice() {
        [r] => match health(r).on_it {
            Some(who) => format!("{r}'s main is red; {who} is on it. {need}"),
            None => format!("{r}'s main is red and nobody is on it. {need}"),
        },
        [] => format!("{need} Every main in {} is green.", o.name),
        many => format!("{} mains are red. {need}", many.len()),
    };
    col().key("org").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Overview", o.name, "org", &p)).child(ui::ask_q(
        s,
        "org",
        Some(crate::choices::statement(&line, !red.is_empty())),
        None,
        || ui::split(s, "org-body", main, side(s, &p), 380.0, 480.0, false, &p),
        &p,
    ))
}

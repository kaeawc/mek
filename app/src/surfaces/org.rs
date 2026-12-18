//! An organization's overview: what needs you there, ranked by what each answer unblocks, then the
//! org as a tree (org > directory > repository), each level tagged with what it sets in words and
//! each repository with main's health. Every row opens where it is decided or one level in.

use mek_ux::Scope;
use mek_ux::rules;
use rune::{Cx, El, Tx, col, row};

use crate::State;
use crate::activity::Status;
use crate::org::Node;
use crate::surfaces::Surface;
use crate::surfaces::inbox;
use crate::surfaces::repos::health;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "org", render }
}

/// A leaked secret interrupts, whatever else waits (security.rs): it leads, above the ranked list.
pub(crate) const INTERRUPT: (&str, &str) = ("Rotate the leaked cloud key", "ledger");

/// The inbox's decisions in the org, in the inbox's order (`mek_ux::inbox`).
fn needs(s: &State) -> Vec<inbox::Need> {
    let repos: Vec<&'static str> = s.org.repos().into_iter().map(|(_, r)| r).collect();
    inbox::needs().into_iter().filter(|n| n.repo == s.org.name || repos.contains(&n.repo)).collect()
}

/// Opens row `i` where it is decided: the interrupt first, then the ranked decisions.
fn open(s: &mut State, i: usize, tx: &mut Tx) {
    if i == 0 {
        s.go_in(Some(INTERRUPT.1), None, "security", tx);
    } else if let Some(n) = needs(s).get(i - 1) {
        let (repo, chunk, number) = (n.repo, n.chunk, n.number);
        if repo == s.org.name {
            s.go_at(Scope::Org, chunk, tx);
        } else {
            s.go_in(Some(repo), number, chunk, tx);
        }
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

/// main's health across `repos`: "1 of 2 mains red", "main green".
fn mains(repos: &[&str]) -> String {
    let red = repos.iter().filter(|r| health(r).red).count();
    match (red, repos.len()) {
        (0, 1) => "main green".to_string(),
        (0, n) => format!("{n} mains green"),
        (r, n) => format!("{r} of {n} mains red"),
    }
}

/// The org as a tree: the org's own rules (opening its settings), each directory with what it
/// sets, nested directories one step further in, and the repositories in each.
fn tree(s: &State, p: &Pal) -> El {
    let o = s.org;
    let all: Vec<&'static str> = o.repos().into_iter().map(|(_, r)| r).collect();
    let mut c = col().key("org-tree").w_full().gap(ui::sp::X1).child(ui::section("org-tree-head", &format!("How {} is set up", o.name), p));
    c = c.child(
        level("org-root".into(), 0.0, all.iter().any(|r| health(r).red), o.name.to_string(), mains(&all), rules::sets(o.rules, 2), p)
            .role("link")
            .focusable(true)
            .on_press(|s: &mut State, tx: &mut Tx| s.go_at(Scope::Org, "settings", tx)),
    );
    walk(s, o.children, 1.0, c, p)
}

fn walk(s: &State, nodes: &'static [Node], depth: f32, mut c: El, p: &Pal) -> El {
    let o = s.org;
    for n in nodes {
        match n {
            Node::Dir(d) => {
                let repos = o.repos_in(d.name);
                let name = d.name;
                c = c.child(
                    level(
                        format!("org-dir-{name}"),
                        depth,
                        repos.iter().any(|r| health(r).red),
                        format!("{name}/"),
                        mains(&repos),
                        rules::sets(d.rules, 2),
                        p,
                    )
                    .role("link")
                    .focusable(true)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.go_dir(name, tx)),
                );
                c = walk(s, d.children, depth + 1.0, c, p);
            }
            Node::Repo(r) => {
                let r = *r;
                let own: Vec<(&str, &str)> = o.repo_rules.iter().filter(|(x, ..)| *x == r).map(|(_, k, v)| (*k, *v)).collect();
                c = c.child(
                    level(format!("org-repo-{r}"), depth, health(r).red, r.to_string(), health(r).line(), rules::sets(&own, 2), p)
                        .role("link")
                        .focusable(true)
                        .on_press(move |s: &mut State, tx: &mut Tx| s.go_repo(r, tx)),
                );
            }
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
    let list = needs(s);
    let mut items: Vec<El> = vec![col().w_full().gap(2.0).child(t(INTERRUPT.0, ui::body(), p.ink)).child(t(
        format!("{} · a leaked secret comes first", INTERRUPT.1),
        ui::small(),
        p.bad,
    ))];
    items.extend(list.iter().map(|n| {
        col().w_full().gap(2.0).child(t(n.short, ui::body(), p.ink)).child(t(
            format!("{} · {}", n.repo, n.unblocks.line()),
            ui::small(),
            p.muted,
        ))
    }));
    let count = items.len();
    let main =
        col()
            .w_full()
            .gap(ui::sp::X4)
            .child(
                col()
                    .w_full()
                    .gap(ui::sp::X1)
                    .child(ui::section("org-needs-head", "Needs you, by what each unblocks", &p))
                    .child(ui::rows_to(s, "org-needs", "fold-org-needs", items, "Lower ranked.", Some(open), &p)),
            )
            .child(tree(s, &p));
    let all: Vec<&'static str> = o.repos().into_iter().map(|(_, r)| r).collect();
    let red: Vec<&str> = all.iter().copied().filter(|r| health(r).red).collect();
    let need = format!("{count} to decide.");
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

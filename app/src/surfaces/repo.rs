//! Repository: one question first, main's state and who is on it, then what needs you here ranked
//! by what each answer unblocks (each opening where it is decided), then its code. Discovery is an
//! experiment: every way of finding repositories is built and measured before one is chosen.

use rune::{Cx, El, Tx, col, row};

use crate::State;
use crate::surfaces::Surface;
use crate::surfaces::inbox;
use crate::surfaces::org::INTERRUPT;
use crate::surfaces::repos::health;
use crate::ui::{self, Pal, Tone, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "repo", render }
}

struct Repo {
    name: &'static str,
    main: (&'static str, Tone),
    spend: &'static str,
    about: &'static str,
}

const REPOS: &[Repo] = &[
    Repo { name: "ledger", main: ("red since #409", Tone::Bad), spend: "$8.94", about: "Invoices, proration and the tenant ledger." },
    Repo { name: "gateway", main: ("green", Tone::Ok), spend: "$4.71", about: "Edge routing, retries and rate limits." },
    Repo { name: "site", main: ("green", Tone::Ok), spend: "$1.17", about: "The public site and its docs." },
];

const TREE: &[(&str, &str, &str)] = &[
    (".github/", "dir", "ci.yml kept beside mek until both agree"),
    ("mek/", "dir", "pull-request.js"),
    ("migrations/", "dir", "41 files"),
    ("src/", "dir", "billing/, ledger/, sync/, api/"),
    ("tests/", "dir", "e2e.rs, proration.rs"),
    ("Cargo.lock", "file", "312 crates"),
    ("Cargo.toml", "file", ""),
    ("README.md", "file", ""),
    ("SECURITY.md", "file", "private reports on"),
];

const RELATED: &[(&str, &str, &str)] = &[
    ("northwind/gateway", "yours", "shares 4 crates and the billing-paths rule"),
    ("public · tallyworks/tally-core", "public", "tot: similar proration logic, 2.1k stars"),
    ("public · ostrich-labs/period", "public", "tot: date-period arithmetic used in src/billing/"),
];

fn repo<'a>(s: &State) -> &'a Repo {
    REPOS.iter().find(|r| r.name == s.repo()).unwrap_or(&REPOS[0])
}

/// Who is fixing a red main, and what they found: shown under the question.
const FIXING: &[(&str, &str, &str, &str)] = &[(
    "ledger",
    "waaagh-ops",
    "g-ops-3",
    "Found it: #409 left a needless borrow in src/billing/period.rs:41, so lint fails. Its fix, #417, is running checks.",
)];

/// The inbox's decisions in this repository, in the inbox's order, after a leaked secret if any.
fn needs(s: &State) -> (bool, Vec<inbox::Need>) {
    let r = repo(s).name;
    (INTERRUPT.1 == r, inbox::needs().into_iter().filter(|n| n.repo == r).collect())
}

/// Opens row `i` where it is decided.
fn open(s: &mut State, i: usize, tx: &mut Tx) {
    let (leak, list) = needs(s);
    let i = if leak {
        if i == 0 {
            s.go_in(Some(INTERRUPT.1), None, "security", tx);
            return;
        }
        i - 1
    } else {
        i
    };
    if let Some(n) = list.get(i) {
        let (repo, chunk, number) = (n.repo, n.chunk, n.number);
        s.go_in(Some(repo), number, chunk, tx);
    }
}

fn need_rows(s: &State, p: &Pal) -> (usize, El) {
    let (leak, list) = needs(s);
    let mut items: Vec<El> = Vec::new();
    if leak {
        items.push(col().w_full().gap(2.0).child(t(INTERRUPT.0, ui::body(), p.ink)).child(t(
            "a leaked secret comes first",
            ui::small(),
            p.bad,
        )));
    }
    items.extend(
        list.iter().map(|n| col().w_full().gap(2.0).child(t(n.short, ui::body(), p.ink)).child(t(n.unblocks.line(), ui::small(), p.muted))),
    );
    let count = items.len();
    let el = if count == 0 {
        ui::para("Nothing here waits on you.", p.muted)
    } else {
        ui::rows_to(s, "repo-needs", "fold-repo-needs", items, "Lower ranked.", Some(open), p)
    };
    (count, col().w_full().gap(ui::sp::X1).child(ui::section("repo-needs-head", "Needs you here, by what each unblocks", p)).child(el))
}

/// main's pass rate per day, the last two weeks.
const HEALTH: &[f32] = &[1.0, 1.0, 0.96, 1.0, 1.0, 0.92, 1.0, 1.0, 1.0, 0.97, 1.0, 1.0, 1.0, 1.0];

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let r = repo(s);
    let h = health(r.name);
    let (count, needs_el) = need_rows(s, &p);
    let line = h.question(r.name, count);
    let tree = || {
        let mut c = col().key("repo-tree").w_full().gap(ui::sp::X1);
        for (name, kind, note) in TREE {
            c = c.child(ui::cells(&[(0.0, t(*name, ui::mono(), if *kind == "dir" { p.accent } else { p.ink }))]).help(note.to_string()));
        }
        c
    };
    let readme = || {
        col()
            .key("repo-readme")
            .w_full()
            .gap(ui::sp::X2)
            .child(ui::para(format!("{} Built and checked by mek: mek/pull-request.js runs on every change.", r.about), p.ink))
            .child(ui::para("Run cargo t before pushing. Billing code needs a person's review.", p.muted))
    };
    let related = || {
        let mut c = col().key("repo-related").w_full().gap(ui::sp::X1);
        for (name, kind, why) in RELATED {
            c = c.child(
                ui::cells(&[
                    (0.0, t(*name, ui::body(), if *kind == "public" { p.muted } else { p.ink })),
                    (70.0, t(*kind, ui::small(), p.faint)),
                ])
                .help(why.to_string()),
            );
        }
        c
    };
    let state = || {
        ui::facts_el(
            "this repository",
            vec![
                ("main", ui::Fact::At(ui::SAMPLE_NOW, format!("{} · run 8812", r.main.0))),
                ("Queue", "2 running, 1 waiting · 3 of 4 machines".into()),
                ("This month", format!("{} of the tenant's $14.82", r.spend).into()),
                ("Pipeline", "mek/pull-request.js · 9 jobs · reuse 71% this week".into()),
                ("Index", "precise: job index reused from run 8812".into()),
            ],
            &p,
        )
    };
    let mut main = col().w_full().gap(ui::sp::X3);
    if let Some((_, who, grant, said)) = FIXING.iter().find(|f| f.0 == r.name && h.red && h.on_it == Some(f.1)) {
        main = main.child(ui::agent_text(who, &format!("grant {grant}"), said, &p).key("repo-fixing"));
    }
    let main = main
        .child(needs_el)
        .child(
            row()
                .w_full()
                .h(28.0)
                .gap(ui::sp::X3)
                .center_y()
                .child(t("main health", ui::small(), p.muted).grow(1.0))
                .child(ui::sparkline(HEALTH, p.ok)),
        )
        .child(ui::more(s, "repo-code", "Code at main", tree, &p))
        .child(ui::more(s, "repo-readme", "README", readme, &p));
    col().key("repo").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Repository", &s.org.path(r.name), "repo", &p)).child(ui::ask_q(
        s,
        "repo",
        Some(crate::choices::statement(&line, h.red)),
        None,
        || {
            ui::split(
                s,
                "repo-body",
                main,
                col().w_full().gap(ui::sp::X3).child(state()).child(ui::more(s, "repo-related", "Related", related, &p)),
                420.0,
                520.0,
                false,
                &p,
            )
        },
        &p,
    ))
}

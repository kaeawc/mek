//! Repository: its state first (main's health, what needs you here), then its code. Discovery is
//! an experiment: every way of finding repositories is built and measured before one is chosen.

use rune::{Cx, El, col, row};

use crate::State;
use crate::surfaces::Surface;
use crate::ui::{self, Pal, Tone, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "repo", render }
}

struct Repo {
    name: &'static str,
    main: (&'static str, Tone),
    needs: &'static str,
    spend: &'static str,
    about: &'static str,
}

const REPOS: &[Repo] = &[
    Repo {
        name: "ledger",
        main: ("red since #409", Tone::Bad),
        needs: "3 changes need you",
        spend: "$8.94",
        about: "Invoices, proration and the tenant ledger.",
    },
    Repo {
        name: "gateway",
        main: ("green", Tone::Ok),
        needs: "1 disputed finding",
        spend: "$4.71",
        about: "Edge routing, retries and rate limits.",
    },
    Repo { name: "site", main: ("green", Tone::Ok), needs: "nothing", spend: "$1.17", about: "The public site and its docs." },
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

fn your_repos(p: &Pal) -> El {
    let mut c = col().key("repo-yours").w_full().gap(ui::sp::X1);
    for r in REPOS {
        c = c.child(
            ui::cells(&[
                (24.0, ui::status(if r.main.1 == Tone::Bad { crate::activity::Status::Error } else { crate::activity::Status::Done }, p)),
                (0.0, t(r.name, ui::body(), p.ink)),
                (140.0, t(r.needs, ui::small(), if r.needs == "nothing" { p.faint } else { p.warn })),
            ])
            .help(format!("{} · {} this month", r.about, r.spend)),
        );
    }
    c
}

/// main's pass rate per day, the last two weeks.
const HEALTH: &[f32] = &[1.0, 1.0, 0.96, 1.0, 1.0, 0.92, 1.0, 1.0, 1.0, 0.97, 1.0, 1.0, 1.0, 1.0];

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let r = repo(s);
    let (line, tone) = match r.main.1 {
        Tone::Bad => (format!("{}'s main is red.", r.name), Tone::Bad),
        _ => (format!("{} is green.", r.name), tone_for(r.needs)),
    };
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
            .child(ui::para(format!("{} Built and checked by mek: `mek/pull-request.js` runs on every change.", r.about), p.ink))
            .child(ui::para("Run `cargo t` before pushing. Billing code needs a person's review.", p.muted))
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
                ("Index", "precise: job `index` reused from run 8812".into()),
            ],
            &p,
        )
    };
    let main = col()
        .w_full()
        .gap(ui::sp::X3)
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
        .child(ui::more(s, "repo-readme", "README", readme, &p))
        .child(ui::more(s, "repo-facts", "All facts", state, &p));
    col().key("repo").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Repository", &s.org.path(r.name), "repo", &p)).child(ui::ask_q(
        s,
        "repo",
        Some(crate::choices::statement(&line, tone == Tone::Bad)),
        None,
        || {
            ui::split(
                s,
                "repo-body",
                main,
                col().w_full().gap(ui::sp::X3).child(your_repos(&p)).child(ui::more(s, "repo-related", "Related", related, &p)),
                420.0,
                520.0,
                false,
                &p,
            )
        },
        &p,
    ))
}

fn tone_for(needs: &str) -> Tone {
    if needs == "nothing" { Tone::Ok } else { Tone::Warn }
}

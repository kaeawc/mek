//! Settings: kept on mek's server, every change audited, each value with where it came from.
//! Access: roles for people and grants for agents, checked by Cedar, with exactly what each can
//! do and which grant allows it. Removal is never instant: archived, exported, then purged.

use rune::{Cx, El, col, row};

use crate::State;
use crate::surfaces::Surface;
use crate::ui::{self, Pal, t};
use mek_ux::Scope;

pub(crate) fn module() -> Surface {
    Surface { chunk: "settings", render }
}

/// Who last set a value where it is set, from the audit log: shown on hover.
const SET_BY: &[(&str, &str)] = &[
    ("review.required", "Sam Rivera · 2026-12-02 · audit #311"),
    ("billing.limit", "Ana Lima · 2026-11-28 · audit #298"),
    ("changes.stale_after", "Sam Rivera · 2026-12-02 · audit #312"),
];

/// One setting as this repository gets it: the value, and where it comes from. A value set on
/// the org or a directory is inherited, and says so.
fn setting(s: &State, key: &'static str, p: &Pal) -> El {
    use crate::org::From;
    let got = match s.level {
        Scope::Org => s.org.rules.iter().find(|(k, _)| *k == key).map(|(_, v)| (*v, From::Org)),
        Scope::Dir => s.org.resolve_dir(&s.dir, key),
        _ => s.org.resolve(&s.repo, key),
    };
    let (value, from) = got.unwrap_or(("unset", From::Org));
    let here = match (&from, s.level) {
        (From::Org, Scope::Org) | (From::Repo, _) => true,
        (From::Dir(d), Scope::Dir) => d.rsplit('/').next() == Some(s.dir.as_str()),
        _ => false,
    };
    let source = if here { "set here".to_string() } else { format!("from {}", from.label()) };
    let by = SET_BY.iter().find(|(k, _)| *k == key).map_or(String::new(), |(_, b)| format!(" · {b}"));
    ui::cells(&[
        (0.0, t(key, ui::body(), p.ink)),
        (130.0, t(value, ui::small(), p.ink)),
        (110.0, t(source.clone(), ui::small(), if here { p.accent } else { p.muted })),
    ])
    .key(format!("setting-{key}"))
    .label(format!("{key}: {value}, {source}"))
    .help(format!("{}{by}", if here { "Set at this scope" } else { "Inherited" }))
}

/// The settings' groups, the same at every scope; each names the keys it holds.
pub(crate) const GROUPS: &[(&str, &[&str])] = &[
    ("General", &[]),
    ("Access", &[]),
    ("Policies", &["review.required", "ci.required_checks", "review.self_approve_wait", "ci.flaky_retry", "changes.stale_after"]),
    ("Limits", &["billing.limit", "ci.machine"]),
    ("Integrations", &[]),
];

/// Policies open first: what most often changes.
pub(crate) const FIRST_GROUP: usize = crate::surfaces::SETTINGS_FIRST_GROUP;

/// Who, role or grant, what it allows, through which rule.
const ACCESS: &[(&str, &str, &str, &str)] = &[
    ("Sam Rivera", "admin (tenant)", "everything on northwind", "role admin"),
    ("Ana Lima", "maintain + billing", "merge, settings, raise limits", "role maintain on ledger; role billing on tenant"),
    (
        "waaagh-impl",
        "grant g-17 for Sam Rivera",
        "push, open changes, claim issues on ledger",
        "grant g-17: repo ledger, actions pr.*, issue.claim",
    ),
    ("waaagh-fix", "grant g-21 for Ana Lima", "push, open changes on ledger and gateway", "grant g-21"),
    (
        "waaagh-ops",
        "grant g-ops-3 for Sam Rivera",
        "alerts, billing request (never raise)",
        "grant g-ops-3: alert.delegate, billing.request",
    ),
    ("review-bot", "grant g-22 for Sam Rivera", "comment, findings", "grant g-22: review.comment"),
];

const AUDIT: &[(&str, &str, &str)] = &[
    ("10:24", "Ana Lima", "claimed billing/ in #412"),
    ("2026-12-02", "Sam Rivera", "changes.stale_after 7 days → 5 days"),
    ("2026-12-02", "Sam Rivera", "review.partial_approval counts toward the whole → lands the part"),
    ("2026-11-28", "Ana Lima", "billing.limit $15.00 → $25.00"),
];

fn access(p: &Pal) -> El {
    let mut c = col().key("access").w_full().gap(ui::sp::X1);
    for (who, role, can, rule) in ACCESS {
        let agent = !who.contains(' ');
        c = c.child(
            ui::cells(&[(0.0, t(*who, ui::body(), if agent { p.agent } else { p.ink })), (160.0, t(*role, ui::small(), p.muted))])
                .help(format!("{can} · {rule}")),
        );
    }
    c
}

fn values(s: &State, keys: &[&'static str], p: &Pal) -> El {
    let mut keys: Vec<&'static str> = keys.to_vec();
    // Values set closest lead; inherited ones follow.
    keys.sort_by_key(|k| match s.org.resolve(&s.repo, k).map(|x| x.1) {
        Some(crate::org::From::Repo) => 0,
        Some(crate::org::From::Dir(_)) => 1,
        _ => 2,
    });
    let mut list = col().key("settings-list").w_full().gap(ui::sp::X1);
    let open = s.is_open("fold-settings");
    let shown = ui::budget(keys.len());
    for k in keys.iter().take(shown) {
        list = list.child(setting(s, k, p));
    }
    if keys.len() > shown {
        list = list.child(ui::fold_line(
            "fold-settings",
            crate::fold::more_line(keys.len() - shown),
            "Hover one for where it comes from.",
            open,
            p,
        ));
        if open {
            for k in keys.iter().skip(shown) {
                list = list.child(setting(s, k, p));
            }
        }
    }
    list
}

fn general(s: &State, p: &Pal) -> El {
    match s.level {
        Scope::Repo => ui::facts(
            "installed and kept",
            &[
                ("Installed", "2026-11-03 through the GitHub App".into()),
                ("Pipeline", "suggested from ci.yml, then edited".into()),
                ("If removed", "archived read-only for 30 days, with a full export".into()),
                ("After 30 days", "mek purges its data and says so".into()),
            ],
            p,
        ),
        Scope::Dir => ui::facts(
            "this directory",
            &[("Path", format!("{} / {}", s.org.name, s.dir)), ("Repositories", s.org.repos_in(&s.dir).join(", "))],
            p,
        ),
        _ => ui::facts(
            "this organization",
            &[
                ("Name", s.org.name.into()),
                ("Directories", if s.org.has_dirs() { s.org.dirs().collect::<Vec<_>>().join(", ") } else { "none".into() }),
            ],
            p,
        ),
    }
}

fn integrations(p: &Pal) -> El {
    ui::facts(
        "connected",
        &[("GitHub App", "installed on every repository".into()), ("Fly Machines", "runs jobs; limit $25 a month".into())],
        p,
    )
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let g = s.settings_group.min(GROUPS.len() - 1);
    let phone = ui::phone();
    let mut nav = if phone {
        row().key("settings-groups").w_full().gap(ui::sp::X1).scroll_x()
    } else {
        col().key("settings-groups").w(140.0).gap(ui::sp::X1)
    }
    .role("tablist")
    .label("Settings groups");
    for (i, (name, _)) in GROUPS.iter().enumerate() {
        let on = i == g;
        nav = nav.child(
            ui::btn(format!("settings-group-{i}"), name, ui::Btn::Secondary, &p)
                .role("tab")
                .a11y_selected(on)
                .fill(if on { p.sel } else { rune::Color::TRANSPARENT })
                .border(0.0, p.line)
                .on_press(move |s: &mut State| s.settings_group = i),
        );
    }
    let content = match GROUPS[g].0 {
        "General" => general(s, &p),
        "Access" => access(&p),
        "Integrations" => integrations(&p),
        _ => values(s, GROUPS[g].1, &p),
    };
    let mut audit = col().key("audit").w_full().gap(ui::sp::X1).child(ui::section("audit-head", "Recent changes", &p));
    let open = s.is_open("fold-audit");
    for (n, (when, who, what)) in AUDIT.iter().enumerate() {
        if n == ui::budget(AUDIT.len()) {
            audit = audit.child(ui::fold_line(
                "fold-audit",
                crate::fold::more_line(AUDIT.len() - n),
                "Older. The log keeps every change.",
                open,
                &p,
            ));
            if !open {
                break;
            }
        }
        audit = audit.child(ui::cells(&[(0.0, t(*what, ui::body(), p.ink)), (90.0, t(*who, ui::small(), p.muted))]).help(when.to_string()));
    }
    let main = if phone {
        col().w_full().gap(ui::sp::X3).child(nav).child(content)
    } else {
        row().w_full().gap(ui::sp::X6).items_start().child(nav).child(col().grow(1.0).shrink().min_w(0.0).child(content))
    };
    let at = match s.level {
        Scope::Org => s.org.name.to_string(),
        Scope::Dir => format!("{}/", s.dir),
        _ => s.repo.clone(),
    };
    let inherited =
        GROUPS[FIRST_GROUP].1.iter().filter(|k| !matches!(s.org.resolve(&s.repo, k).map(|x| x.1), Some(crate::org::From::Repo))).count();
    let line = match s.level {
        Scope::Org => format!("{} sets {} defaults.", s.org.name, s.org.rules.len()),
        _ => format!("{inherited} policies are inherited here."),
    };
    col().key("settings").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Settings", &at, "settings", &p)).child(ui::ask_q(
        s,
        "settings",
        Some(crate::choices::statement(&line, false)),
        None,
        || ui::split(s, "settings-body", main, audit, 420.0, 520.0, false, &p),
        &p,
    ))
}

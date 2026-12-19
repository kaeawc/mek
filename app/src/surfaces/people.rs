//! People: who can do what in the organization, people and agents alike, most able first
//! (`mek_ux::access::Can`). A person acts through a role, an agent through a grant a person gave;
//! each row says what it allows, in words, and where.

use mek_ux::Scope;
use mek_ux::access::Can;
use mek_ux::agent::grant_words;
use rune::{Cx, El, Tx, col};

use crate::State;
use crate::surfaces::Surface;
use crate::surfaces::agents::AGENTS;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "people", render }
}

/// Name, role, where, through which rule.
const PEOPLE: &[(&str, &str, &str, &str)] = &[
    ("Sam Rivera", "admin", "northwind", "role admin on the org"),
    ("Ana Lima", "maintain, billing", "ledger", "role maintain on ledger; billing on the org"),
    ("Lee Park", "write", "web/", "role write on web/"),
    ("Kim Oduya", "read", "northwind", "role read on the org"),
];

/// A member as the list shows it.
struct Member {
    name: &'static str,
    agent: bool,
    can: Can,
    /// Where it applies, in a few words.
    at: String,
    /// What the detail says, key and value.
    facts: Vec<(&'static str, String)>,
}

fn dollars(cents: u32) -> String {
    format!("${}.{:02}", cents / 100, cents % 100)
}

/// People, then agents, each sorted most able first (a stable sort keeps people first).
fn members() -> Vec<Member> {
    let mut v: Vec<Member> = PEOPLE
        .iter()
        .map(|&(name, role, at, rule)| Member {
            name,
            agent: false,
            can: Can::of_role(role),
            at: at.to_string(),
            facts: vec![("Role", role.to_string()), ("Where", at.to_string()), ("Through", rule.to_string())],
        })
        .collect();
    v.extend(AGENTS.iter().map(|a| {
        let at = match a.repos {
            [one] => one.to_string(),
            [a, b] => format!("{a}, {b}"),
            many => format!("{} repositories", many.len()),
        };
        let spent = if a.spend.1 == 0 {
            "nothing; no machine time".to_string()
        } else {
            format!("{} of {} this month", dollars(a.spend.0), dollars(a.spend.1))
        };
        Member {
            name: a.name,
            agent: true,
            can: Can::of_grant(a.may),
            at,
            facts: vec![("Grant", format!("{} for {}", a.grant, a.owner)), ("Allows", grant_words(a.may, a.repos)), ("Spent", spent)],
        }
    }));
    v.sort_by_key(|m| m.can);
    v
}

fn detail(m: &Member, p: &Pal) -> El {
    let mut c = col()
        .key("person-detail")
        .w_full()
        .gap(ui::sp::X3)
        .child(t(m.name, ui::strong(), if m.agent { p.agent } else { p.ink }))
        .child(ui::kv("Kind", if m.agent { "agent" } else { "person" }, p))
        .child(ui::kv("Can", m.can.words().trim_start_matches("can "), p));
    for (k, v) in &m.facts {
        c = c.child(ui::kv(k, v.clone(), p));
    }
    c
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let all = members();
    let items: Vec<El> = all
        .iter()
        .map(|m| {
            let kind = if m.agent { "agent · " } else { "" };
            col().w_full().gap(2.0).child(t(m.name, ui::body(), if m.agent { p.agent } else { p.ink })).child(t(
                format!("{kind}{} · {}", m.can.words(), m.at),
                ui::small(),
                p.muted,
            ))
        })
        .collect();
    let sel = s.selected().min(all.len() - 1);
    let rows = ui::rows(s, "people-list", "fold-people", items, "Fewer rights, fewest last.", &p);
    let agents = all.iter().filter(|m| m.agent).count();
    let rules = all.iter().filter(|m| m.can == Can::Rules).count();
    let many = |n: usize, one: &str, more: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {more}") };
    let line = format!(
        "{} members: {}, {}; {} rules.",
        all.len(),
        many(all.len() - agents, "person", "people"),
        many(agents, "agent", "agents"),
        if rules == 1 { "1 changes".to_string() } else { format!("{rules} change") }
    );
    let mut side = col().w_full().gap(ui::sp::X3).child(detail(&all[sel], &p));
    if all[sel].agent {
        side = side.child(
            ui::link_row("people-agent".to_string(), 0, false, &p, t("What it is doing now", ui::body(), p.accent))
                .on_press(|s: &mut State, tx: &mut Tx| s.go_at(Scope::Org, "agents", tx)),
        );
    }
    if let Some(h) = ui::hint(s, "members", "Agents are members too: each acts under a grant for a person, and only as it allows.", &p) {
        side = side.child(h);
    }
    col().key("people").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "People", s.org.name, "people", &p)).child(ui::ask_q(
        s,
        "people",
        Some(crate::choices::statement(&line, false)),
        None,
        || ui::split(s, "people-body", rows, side, 380.0, 480.0, false, &p),
        &p,
    ))
}

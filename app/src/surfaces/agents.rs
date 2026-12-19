//! Agents: what each is doing now, and whom it waits on, the ones that wait on you first
//! (`mek_ux::agent::Now`); its change and last action; its grant in words. Idle agents come last.
//! No live bar: a sparkline of updates said nothing a row doesn't.
//! At a repository's scope, the agents that may act there.

use mek_ux::Scope;
use mek_ux::agent::{Now, grant_words};
use rune::{Color, Cx, El, col, row};

use crate::State;
use crate::activity::Status;
use crate::surfaces::Surface;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "agents", render }
}

/// An agent, as the list shows it.
pub(crate) struct Agent {
    pub(crate) name: &'static str,
    pub(crate) grant: &'static str,
    /// Whose grant it is.
    pub(crate) owner: &'static str,
    pub(crate) may: &'static [&'static str],
    pub(crate) repos: &'static [&'static str],
    pub(crate) now: Now,
    /// What it is doing, in a few words; empty when idle.
    pub(crate) doing: &'static str,
    /// Whom or what it waits on, when it waits.
    pub(crate) waits: &'static str,
    pub(crate) change: &'static str,
    /// What it did last, and how many minutes ago.
    pub(crate) last: (&'static str, i64),
    /// Spent this month and the grant's limit a month, in cents (as Billing shows them).
    pub(crate) spend: (u32, u32),
}

/// In the list's order: by `Now`, then as they came.
pub(crate) const AGENTS: &[Agent] = &[
    Agent {
        name: "waaagh-impl",
        grant: "g-17",
        owner: "Sam Rivera",
        may: &["push", "open changes", "claim issues"],
        repos: &["ledger"],
        now: Now::WaitsOnYou,
        doing: "prorating invoices on plan change",
        waits: "your approval of 3 billing hunks",
        change: "ledger #412",
        last: ("pushed patchset 3", 6),
        spend: (620, 1000),
    },
    Agent {
        name: "waaagh-fix",
        grant: "g-21",
        owner: "Ana Lima",
        may: &["push", "open changes"],
        repos: &["ledger", "gateway"],
        now: Now::WaitsOnOther,
        doing: "reverting one hunk of #409",
        waits: "checks: 4 of 9 running",
        change: "gateway #77",
        last: ("pushed the revert", 2),
        spend: (205, 500),
    },
    Agent {
        name: "waaagh-ops",
        grant: "g-ops-3",
        owner: "Sam Rivera",
        may: &["send alerts", "ask for a higher limit"],
        repos: &["ledger", "gateway", "site"],
        now: Now::Working,
        doing: "upgrading fastparse-x for the advisory",
        waits: "",
        change: "ledger #418",
        last: ("updating the lock file", 1),
        spend: (94, 300),
    },
    Agent {
        name: "review-bot",
        grant: "g-22",
        owner: "Sam Rivera",
        may: &["comment", "file findings"],
        repos: &["ledger", "gateway", "site", "handbook", "infra"],
        now: Now::Idle,
        doing: "",
        waits: "",
        change: "",
        last: ("found the rounding in #412", 22),
        spend: (0, 0),
    },
];

fn dollars(cents: u32) -> String {
    format!("${}.{:02}", cents / 100, cents % 100)
}

fn status(now: Now) -> Status {
    match now {
        Now::WaitsOnYou => Status::Blocked,
        Now::WaitsOnOther | Now::Working => Status::Working,
        Now::Idle => Status::Idle,
    }
}

/// The row's second line: whom it waits on, or its change and last action, with when.
fn second(a: &Agent, tone: Color, p: &Pal) -> El {
    let at = ui::ago_min(a.last.1);
    match a.now {
        Now::WaitsOnYou => t(format!("waits on you: {}", a.waits), ui::small(), tone),
        Now::WaitsOnOther => t(format!("waits on {}", a.waits), ui::small(), tone),
        Now::Working => ui::with_when(format!("{} · {}", a.change, a.last.0), at, ui::small(), tone, p),
        Now::Idle => ui::with_when(format!("last {}", a.last.0), at, ui::small(), tone, p),
    }
}

fn detail(s: &State, a: &Agent, p: &Pal) -> El {
    let mut c = col().key("agent-detail").w_full().gap(ui::sp::X3).child(t(a.name, ui::strong(), p.agent));
    if !a.doing.is_empty() {
        c = c.child(ui::para(format!("Is {}.", a.doing), p.ink));
    }
    if !a.waits.is_empty() {
        c = c.child(ui::kv("Waits on", a.waits, p));
    }
    if !a.change.is_empty() {
        c = c.child(ui::kv(ui::say("Change"), a.change, p));
    }
    c.child(ui::kv_when("Last", ui::ago_min(a.last.1), a.last.0, p))
        .child(ui::section("agent-grant", &format!("Grant {} for {}", a.grant, a.owner), p))
        .child(ui::para(grant_words(a.may, a.repos), p.ink))
        .child(ui::kv(
            "Spent this month",
            if a.spend.1 == 0 { "nothing; no machine time".to_string() } else { format!("{} of {}", dollars(a.spend.0), dollars(a.spend.1)) },
            p,
        ))
        .children(ui::hint(
            s,
            "grant",
            "A grant is what a person lets an agent do: where it may act and how much it may spend. Every line it writes is marked as its own.",
            p,
        ))
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let list: Vec<&Agent> = AGENTS.iter().filter(|a| s.level() != Scope::Repo || a.repos.contains(&s.repo())).collect();
    let on_you = list.iter().filter(|a| a.now == Now::WaitsOnYou).count();
    let busy = list.iter().filter(|a| a.now != Now::Idle).count();
    let line = match on_you {
        0 => format!("{busy} of {} agents are working; none waits on you.", list.len()),
        1 => format!("1 agent waits on you; {busy} of {} are working.", list.len()),
        n => format!("{n} agents wait on you; {busy} of {} are working.", list.len()),
    };
    let items: Vec<El> = list
        .iter()
        .map(|a| {
            let tone = if a.now == Now::WaitsOnYou { p.warn } else { p.muted };
            row()
                .w_full()
                .min_h(ui::hit(44.0))
                .py(ui::sp::X1)
                .gap(ui::sp::X3)
                .center_y()
                .child(row().w(16.0).justify_center().child(ui::status(status(a.now), &p)))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .child(
                            row()
                                .gap(ui::sp::X2)
                                .child(t(a.name, ui::body(), p.agent))
                                .child(t(if a.doing.is_empty() { "idle" } else { a.doing }, ui::body(), p.muted).shrink()),
                        )
                        .child(second(a, tone, &p)),
                )
                .help(format!("grant {} for {}", a.grant, a.owner))
        })
        .collect();
    let sel = s.selected().min(list.len().saturating_sub(1));
    let rows = ui::rows(s, "agent-list", "fold-agents", items, "Ranked below the ones above; idle agents last.", &p);
    let side = list.get(sel).map_or(col(), |a| detail(s, a, &p));
    let q = if on_you > 0 { crate::choices::waiting(&line) } else { crate::choices::statement(&line, false) };
    col().key("agents").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Agents", "", "agents", &p)).child(ui::ask_q(
        s,
        "agents",
        Some(q),
        None,
        || ui::split(s, "agents-body", rows, side, 380.0, 480.0, false, &p),
        &p,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_are_listed_in_their_order() {
        assert!(AGENTS.windows(2).all(|w| w[0].now <= w[1].now), "waiting on you first, idle last");
        assert!(AGENTS.iter().all(|a| a.doing.is_empty() == (a.now == Now::Idle)), "an agent at work says what it does");
        assert!(AGENTS.iter().all(|a| a.waits.is_empty() == !matches!(a.now, Now::WaitsOnYou | Now::WaitsOnOther)));
    }
}

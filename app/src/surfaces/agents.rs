//! Agents: each grant, whose it is, what it may do, and what it is doing now. At a repository's
//! scope, the agents that may act there.

use mek_ux::Scope;
use rune::{Cx, El, col};

use crate::State;
use crate::activity::Status;
use crate::surfaces::Surface;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "agents", render }
}

/// Agent, grant, for whom, what it may do, repositories, doing now.
type Agent = (&'static str, &'static str, &'static str, &'static str, &'static [&'static str], &'static str);

const AGENTS: &[Agent] = &[
    ("waaagh-impl", "g-17", "Sam Rivera", "push, open changes, claim issues", &["ledger"], "Waiting on your review of #412"),
    ("waaagh-fix", "g-21", "Ana Lima", "push, open changes", &["ledger", "gateway"], "Reverting a hunk of #409 in #77"),
    (
        "waaagh-ops",
        "g-ops-3",
        "Sam Rivera",
        "alerts, ask for a higher limit",
        &["ledger", "gateway", "site"],
        "Upgrading fastparse-x in #418",
    ),
    ("review-bot", "g-22", "Sam Rivera", "comment, findings", &["ledger", "gateway", "site", "handbook", "infra"], ""),
];

fn detail(a: &Agent, p: &Pal) -> El {
    col()
        .key("agent-detail")
        .w_full()
        .gap(ui::sp::X3)
        .child(t(a.0, ui::strong(), p.agent))
        .child(ui::kv("Grant", format!("{} for {}", a.1, a.2), p))
        .child(ui::kv("May", a.3, p))
        .child(ui::kv("Where", a.4.join(", "), p))
        .child(if a.5.is_empty() { t("Idle", ui::small(), p.muted) } else { ui::agent_text(a.0, a.1, a.5, p) })
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let list: Vec<_> = AGENTS.iter().filter(|a| s.level != Scope::Repo || a.4.contains(&s.repo.as_str())).collect();
    let busy = list.iter().filter(|a| !a.5.is_empty()).count();
    let line = format!("{busy} of {} agents are working.", list.len());
    let items: Vec<El> = list
        .iter()
        .map(|a| {
            let st = if a.5.is_empty() { Status::Idle } else { Status::Working };
            ui::cells(&[(24.0, ui::status(st, &p)), (0.0, t(a.0, ui::body(), p.agent)), (80.0, t(a.1, ui::small(), p.muted))])
                .help(format!("for {}", a.2))
        })
        .collect();
    let sel = s.selected().min(list.len().saturating_sub(1));
    let rows = ui::rows(s, "agent-list", "fold-agents", items, "Idle agents.", &p);
    let side = list.get(sel).map_or(col(), |a| detail(a, &p));
    let trend = if s.feed.series.agents.len() >= 2 { s.feed.series.agents.clone() } else { ui::sample_trend("agents", 24) };
    col().key("agents").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Agents", "", "agents", &p)).child(ui::ask_q(
        s,
        "agents",
        Some(crate::choices::statement(&line, false)),
        Some(ui::sparkline(&trend, p.agent).help("Agent updates, live")),
        || ui::split(s, "agents-body", rows, side, 380.0, 480.0, false, &p),
        &p,
    ))
}

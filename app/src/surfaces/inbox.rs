//! Inbox: coming back. Only the decisions that need you, each with its verb; everything else
//! folded by cause into one line per kind, a step away.
//!
//! Every item is an activity record (`crate::activity`); its path is the fold, so the forty runs
//! a bad merge turned red are one line. The grouping and ranking stand in for tot.

use rune::{Cx, El, Tx, col, row};

use crate::State;
use crate::activity::{Kind, Record, Rollup, Status, rollup};
use crate::fold::{self, Class, Folded};
use crate::surfaces::Surface;
use crate::ui::{self, Pal, t};
use mek_ux::inbox::Unblocks;

pub(crate) fn module() -> Surface {
    Surface { chunk: "inbox", render }
}

/// A decision: the record, the action that answers it, and who asked.
struct Decision {
    /// The row's title: a few words. The record's title is the detail.
    short: &'static str,
    /// Where it is.
    repo: &'static str,
    record: Record,
    action: &'static str,
    agent: Option<(&'static str, &'static str, &'static str)>,
    why: &'static str,
    /// What answering it unblocks: the inbox's order (`mek_ux::inbox`).
    unblocks: Unblocks,
    /// How long it has waited on you, in minutes.
    waited: i64,
}

/// The blocked records routed to you, ranked by what each answer unblocks: agents, then merges,
/// then people (`mek_ux::inbox`). How long one has waited doesn't rank it yet; tot will rank
/// within a tie, once it is wired. Live decisions show above these, newest first, until the
/// server's records say what they unblock.
fn decisions() -> Vec<Decision> {
    let mut v = vec![
        Decision {
            short: "Billing hunks in #412",
            repo: "ledger",
            record: Record::blocked("ledger/412/review", "mek", Kind::Permission)
                .title("#412 Prorate invoices on plan change: 3 hunks under billing/ wait on you"),
            action: "review.approve",
            agent: Some((
                "waaagh-impl",
                "grant g-17 (for Sam Rivera)",
                "Patchset 3 is pushed. The billing hunks wait on your approval; #415 is stacked on #412 and lands after it.",
            )),
            why: "you approve changes to billing/ (rule billing-paths)",
            unblocks: Unblocks::new(1, 2, 0),
            waited: 12,
        },
        Decision {
            short: "Disputed finding on #88",
            repo: "gateway",
            record: Record::blocked("gateway/88/review", "claude-code", Kind::Question)
                .title("#88 Agent disputes a blocking finding on the retry budget"),
            action: "review.resolve",
            agent: Some((
                "waaagh-impl",
                "grant g-17 (for Sam Rivera)",
                "The budget is per route, not global; the finding reads it as global. Test retry_budget_per_route covers it.",
            )),
            why: "a blocking finding is disputed and only you decide",
            unblocks: Unblocks::new(1, 1, 0),
            waited: 40,
        },
        Decision {
            short: "Raise the limit to $40",
            repo: "northwind",
            record: Record::blocked("northwind/billing/limit", "mek", Kind::Permission)
                .title("Agent asks for a higher limit: $25.00 to $40.00 this month"),
            action: "billing.limit",
            agent: Some((
                "waaagh-ops",
                "grant g-ops-3 (for Sam Rivera)",
                "Forecast reaches $21.40 by Dec 31; two release branches will add about $9. Requesting $40.",
            )),
            why: "only a billing admin raises a limit",
            unblocks: Unblocks::new(1, 0, 0),
            waited: 60,
        },
        Decision {
            short: "fastparse-x bump in #418",
            repo: "ledger",
            record: Record::blocked("ledger/418/review", "mek", Kind::Permission)
                .title("#418 fastparse-x 1.4.0 to 1.4.2 for the advisory: policy needs a person on dependencies"),
            action: "review.approve",
            agent: Some((
                "waaagh-ops",
                "grant g-ops-3 (for Sam Rivera)",
                "Opened #418 for the advisory you delegated. Lock diff only; all checks green.",
            )),
            why: "rule deps-need-a-person",
            unblocks: Unblocks::new(0, 1, 0),
            waited: 120,
        },
        Decision {
            short: "Renew GitHub App access",
            repo: "gateway",
            record: Record::blocked("gateway/app/token", "mek", Kind::Auth)
                .title("The GitHub App's access to gateway lapsed: sign in to renew it"),
            action: "settings.grant",
            agent: None,
            why: "only an owner can renew an installation",
            unblocks: Unblocks::new(0, 3, 0),
            waited: 180,
        },
        Decision {
            short: "Docs version for #77",
            repo: "site",
            record: Record::blocked("site/77/issue", "claude-code", Kind::Question)
                .title("#77 Agent asks which docs version the fixed anchors should target"),
            action: "issues.view",
            agent: Some((
                "waaagh-fix",
                "grant g-21 (for Ana Lima)",
                "Both v2 and v3 docs link to the moved anchors. Fix v3 only, or both?",
            )),
            why: "you filed #77",
            unblocks: Unblocks::new(1, 0, 1),
            waited: 1440,
        },
    ];
    v.sort_by(|a, b| a.unblocks.rank(&b.unblocks));
    v
}

/// One decision as another surface lists it: the org's Overview ranks the same records the same way.
pub(crate) struct Need {
    pub short: &'static str,
    pub repo: &'static str,
    /// Where it is decided: the action's surface.
    pub chunk: &'static str,
    /// The change or issue it is on, if its title names one.
    pub number: Option<u32>,
    pub unblocks: Unblocks,
}

/// The inbox's decisions in its order, with where each is decided.
pub(crate) fn needs() -> Vec<Need> {
    decisions()
        .into_iter()
        .map(|d| Need {
            short: d.short,
            repo: d.repo,
            chunk: d.action.split('.').next().unwrap_or("inbox"),
            number: d
                .record
                .title
                .as_deref()
                .and_then(|t| t.strip_prefix('#').and_then(|t| t.split(' ').next()).and_then(|n| n.parse().ok())),
            unblocks: d.unblocks,
        })
        .collect()
}

const TITLES: &[(&str, &str)] = &[
    ("ledger", "Batch ledger writes per tenant"),
    ("site", "Fix broken anchors in the docs sidebar"),
    ("gateway", "Count rejected requests per route"),
    ("ledger", "Index invoices by customer and period"),
    ("site", "Move pricing table to the shared layout"),
];

/// Everything that happened while you were away and needed no one: 40 runs a bad merge turned
/// red, one advisory across three repositories, a burst of flaky failures, two changes an agent
/// is fixing, seventeen delegated sessions and fourteen merges.
fn activity() -> Vec<Record> {
    let mut v = Vec::new();
    for k in 0..40 {
        v.push(
            Record::new(&format!("ledger/main/run-{}", 8700 + k), "mek", Status::Error)
                .title(&format!("run {} red: ledger::sync after #411", 8700 + k)),
        );
    }
    for repo in ["ledger", "gateway", "site"] {
        v.push(
            Record::new(&format!("advisory/fastparse-x/{repo}"), "claude-code", Status::Working)
                .title(&format!("fastparse-x 1.4.0 on {repo}: fix delegated to your agent")),
        );
    }
    for k in 0..9 {
        v.push(
            Record::new(&format!("flaky/gateway-retry/run-{}", 8650 + k), "mek", Status::Error)
                .title("retry_budget_per_route failed once, passed on the same inputs"),
        );
    }
    for (n, what) in [(410, "Retry upstream 503s with jittered backoff"), (407, "Drop TLS 1.2 fallback for internal routes")] {
        v.push(
            Record::new(&format!("gateway/{n}/ci"), "mek", Status::Error)
                .title(&format!("#{n} {what}: lint red, the agent is fixing forward")),
        );
    }
    for k in 0..17 {
        let (repo, what) = TITLES[k % TITLES.len()];
        v.push(
            Record::new(&format!("{repo}/{}/agent", 380 + k), "claude-code", Status::Working)
                .title(&format!("#{} {what}: agent working", 380 + k))
                .progress((k * 13 % 90) as u8 + 5),
        );
    }
    for k in 0..14 {
        let (repo, what) = TITLES[(k + 2) % TITLES.len()];
        v.push(Record::new(&format!("{repo}/{}/merge", 395 + k), "mek", Status::Done).title(&format!(
            "#{} {what}: merged, {} jobs reused",
            395 + k,
            3 + k % 4
        )));
    }
    v
}

/// The cause a folded path stands for: one line however many records it holds.
fn cause(path: &str) -> Option<(&'static str, &'static str)> {
    Some(match path {
        "ledger/main" => ("ledger main red", "One bad merge (#411) turned 40 runs red. Ana Lima's agent is reverting a hunk."),
        "advisory/fastparse-x" => ("fastparse-x advisory", "One advisory on 3 repositories, delegated to your agent. #418 waits on you."),
        "flaky/gateway-retry" => ("flaky retry test", "Failed, then passed on the same inputs. Evidence kept, never retried."),
        _ => return None,
    })
}

/// Folds the day: rollups by path, causes first, then one line per state.
fn folded(recs: &[Record]) -> (Vec<Rollup>, Folded) {
    let ups = rollup(recs, 2);
    let mut f = fold::fold(ups.len(), 7, |i| {
        let u = &ups[i];
        if let Some((group, why)) = cause(&u.path) {
            return Class::Fold { group, why };
        }
        match u.state {
            Status::Blocked => Class::Decide(0),
            Status::Done => Class::Fold { group: "merged", why: "Green and merged without you." },
            Status::Working => Class::Fold { group: "agents working", why: "Delegated under your grants." },
            Status::Error => Class::Fold { group: "agents fixing", why: "Red; an agent is fixing each." },
            Status::Idle => Class::Fold { group: "idle", why: "Nothing to do." },
        }
    });
    // A cause is the news: it goes first, however few paths it holds.
    f.groups.sort_by_key(|g| cause(&ups[g.members[0]].path).is_none());
    (ups, f)
}

/// A decision that arrived on the live feed: blocked, newest first.
/// A live decision's row, rebuilt only when its record changes (`rune::memo`, keyed by the
/// record's id and the pane it is in, so an update to one row leaves the others as they were, and
/// two inbox panes keep a row each).
fn live_row(j: usize, r: &Record, first: bool, p: &Pal) -> El {
    let version = (j, r.state, r.progress, r.title.clone(), r.msg.clone(), first, p.dark, ui::phone());
    let (r, p) = (r.clone(), *p);
    let shared = ui::drawing().filter(|d| d.size.is_some()).map(|d| d.id);
    rune::memo(live_memo_id(shared, &r.id), version, move || build_live_row(j, &r, first, &p))
}

/// The memo id, and so the key, of a live decision's row: memo ids are the window's, so in a
/// pane that shares the window (`shared`) it names the pane too.
pub(crate) fn live_memo_id(shared: Option<u32>, id: &str) -> String {
    match shared {
        Some(pane) => format!("decision-live-{pane}-{id}"),
        None => format!("decision-live-{id}"),
    }
}

#[cfg(test)]
thread_local! {
    static LIVE_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many live rows this thread built: a test-build count, for the test that one update rebuilds
/// one row. Per thread, so tests that draw live rows at the same time don't count each other's.
#[cfg(test)]
pub(crate) fn live_builds() -> usize {
    LIVE_BUILDS.with(std::cell::Cell::get)
}

fn build_live_row(j: usize, r: &Record, _first: bool, p: &Pal) -> El {
    #[cfg(test)]
    LIVE_BUILDS.with(|n| n.set(n.get() + 1));
    let title = r.title.clone().unwrap_or_default();
    let line = row().w_full().min_h(ui::hit(44.0)).py(ui::sp::X1).gap(ui::sp::X3).center_y().child(ui::status(r.state, p)).child(
        col()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .child(t(title, ui::strong(), p.ink))
            .child(t(live_detail(r), ui::small(), p.muted).key(format!("decision-live-detail-{}", r.id))),
    );
    let (repo, number, to) = live_opens(&r.id);
    ui::link_row(format!("decision-live-{}", r.id), LIVE + j, false, p, line)
        .help(format!("Opens {}", where_word(to)))
        .on_press(move |s: &mut State, tx: &mut Tx| s.go_in(repo.as_deref(), number, to, tx))
}

/// A live row's one detail: the first error when it has one (a red main, a red run), else where it is.
pub(crate) fn live_detail(r: &Record) -> String {
    r.msg.clone().unwrap_or_else(|| r.id.split('/').next().unwrap_or("").to_string())
}

/// Where a live decision opens, by its path's shape, so a repository named like a surface still
/// opens as one: a red main (`<repo>/main`) on that repository's checks; a change
/// (`<repo>/cr/<n>`, or `<repo>/<n>/...`) where it is reviewed, in its repository; an agent's
/// session (`agents/<a>/<s>`) on agents; a limit (`billing/<scope>`) on billing; anything else,
/// such as a stranger's request or report, where it is reviewed. A run is never a decision (only
/// blocked records are), so none opens from here.
pub(crate) fn live_opens(id: &str) -> (Option<String>, Option<u32>, &'static str) {
    let segs: Vec<&str> = id.split('/').collect();
    let repo = || segs.first().map(|r| (*r).to_string());
    match segs.as_slice() {
        [_, "main"] => (repo(), None, "queue"),
        [_, "cr", n, ..] if n.parse::<u32>().is_ok() => (repo(), n.parse().ok(), "review"),
        ["report" | "request", _] => (None, None, "review"),
        [_, n, ..] if n.parse::<u32>().is_ok() => (repo(), n.parse().ok(), "review"),
        ["agents", _, _] => (None, None, "agents"),
        ["billing", _] => (None, None, "billing"),
        _ => (None, None, "review"),
    }
}

/// Where a row opens, in words, for its tooltip.
fn where_word(chunk: &str) -> &'static str {
    mek_ux::SURFACES.iter().find(|x| x.chunk == chunk).map_or("it", |x| x.title)
}

/// Selection index of the first live decision.
const LIVE: usize = 1000;

fn decision_row(n: usize, d: &Decision, on: bool, _first: bool, p: &Pal) -> El {
    let r = &d.record;
    let line = row()
        .w_full()
        .min_h(ui::hit(44.0))
        .py(ui::sp::X1)
        .gap(ui::sp::X3)
        .center_y()
        .child(ui::status(r.state, p))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .child(t(d.short, ui::strong(), p.ink))
                .child(t(format!("{} · {}", d.repo, d.unblocks.line()), ui::small(), p.muted).key(format!("decision-{n}-unblocks"))),
        )
        .child(t(ui::action(d.action).label, ui::small(), p.muted));
    let to = ui::action(d.action).surface();
    ui::link_row(format!("decision-{n}"), n, on, p, line)
        .label(d.short)
        .help(format!("Opens {}", where_word(to)))
        .on_press(move |s: &mut State, tx: &mut Tx| s.go_chunk(to, tx))
}

fn detail(s: &State, d: &Decision, p: &Pal) -> El {
    let r = &d.record;
    let mut c = col()
        .key("inbox-detail")
        .w_full()
        .gap(ui::sp::X3)
        .child(row().child(ui::status_word(r.state, p)))
        .child(ui::para(r.title.clone().unwrap_or_default(), p.ink))
        .child(ui::kv("Answering it", d.unblocks.line(), p).key("inbox-unblocks"))
        .child(ui::kv_when("Waiting on you", ui::ago_min(d.waited), "", p));
    if let Some((agent, grant, said)) = d.agent {
        c = c.child(ui::agent_text(agent, grant, said, p));
    }
    let why = d.why;
    let (id, app, waits, verb, cli) =
        (r.id.clone(), r.app.clone(), r.kind.map_or("", Kind::word), r.kind.map_or("", Kind::verb), ui::action(d.action).cli());
    let routing_open = s.is_open("inbox-routing");
    c.child(ui::more(
        s,
        "inbox-why",
        "Why it's yours",
        move || {
            col()
                .w_full()
                .gap(ui::sp::X2)
                .child(ui::kv("Routed to you", why, p))
                .child(ui::kv("Waits for", waits, p))
                .child(ui::kv("Reported by", app, p))
                .child(ui::fold_line("inbox-routing", "How mek routed it".into(), "", routing_open, p))
                .children(routing_open.then(|| {
                    ui::facts(
                        "routing",
                        &[
                            ("Record", id),
                            ("Answer with", format!("{verb} ({cli})")),
                            ("Seen on", "web, desktop, cli".into()),
                            ("Stranger's words", "none: may go to an agent".into()),
                        ],
                        p,
                    )
                    .key("inbox-routing-body")
                }))
        },
        p,
    ))
}

/// The records under one folded line, a step away.
fn opened(key: &'static str, recs: Vec<Record>, p: &Pal) -> El {
    let n = recs.len();
    let dark = p.dark;
    let h = ui::row_h(32.0);
    col().key(format!("{key}-rows")).w_full().h((n.min(8) as f32) * h + 2.0).child(ui::vlist(
        &format!("{key}-list"),
        n,
        32.0,
        move |_s: &State, i| format!("rec-{i}").into(),
        move |_s: &State, i| {
            let p = ui::pal(dark);
            let r = &recs[i];
            ui::cells(&[
                (24.0, ui::status(r.state, &p)),
                (0.0, t(r.title.clone().unwrap_or_default(), ui::body(), p.ink)),
                (90.0, t(&r.app, ui::small(), p.muted)),
            ])
            .px(ui::sp::X2)
            .h(h)
        },
    ))
}

fn open_handled(s: &mut State) {
    if !s.is_open("inbox-handled") {
        s.toggle_open("inbox-handled");
    }
}

const FOLD_KEYS: &[&str] = &["fold-0", "fold-1", "fold-2", "fold-3", "fold-4", "fold-5", "fold-6", "fold-7"];

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let all = decisions();
    let mut recs = activity();
    recs.extend(s.feed.handled().cloned());
    let (ups, f) = folded(&recs);
    let handled = recs.len();
    // The live and fixed decisions, counted first: the budget is what fits.
    let budget = ui::budget(
        s.feed.decisions().len().min(match &s.held {
            Some(ids) => ids.len(),
            None => usize::MAX,
        }) + all.len().saturating_sub(s.cleared),
    );
    // Live decisions first, newest first; while the list is held, only the ones it showed.
    let live_all = s.feed.decisions();
    let live: Vec<&Record> = match &s.held {
        Some(ids) => live_all.iter().copied().filter(|r| ids.contains(&r.id)).collect(),
        None => live_all.clone(),
    };
    let fresh = live_all.len() - live.len();
    // `inbox.done` clears from the top of the fixed ones.
    let ds: Vec<(usize, &Decision)> = all.iter().enumerate().skip(s.cleared).collect();
    let total = live.len() + ds.len();
    let sel = s.selected().clamp(s.cleared.min(all.len().saturating_sub(1)), all.len().saturating_sub(1));

    let mut list = col()
        .key("decisions")
        .role("listbox")
        .label("Needs you")
        .w_full()
        .gap(ui::sp::X1)
        .on_hover_change(|s: &mut State, on: bool, _tx: &mut Tx| s.hold(on))
        .chain_on_focus_within_change(|s: &mut State, on: bool, _tx: &mut Tx| s.hold(on));
    if fresh > 0 {
        list = list.child(
            ui::btn("inbox-new".into(), &format!("{fresh} new"), ui::Btn::Secondary, &p)
                .label(format!("{fresh} new decisions"))
                .help("New decisions wait here while you point at the list")
                .on_press(|s: &mut State| s.held = None),
        );
    }
    let mut k = 0;
    for (j, r) in live.iter().enumerate() {
        if k < budget {
            list = list.child(live_row(j, r, false, &p));
        }
        k += 1;
    }
    for &(n, d) in &ds {
        if k < budget {
            list = list.child(decision_row(n, d, n == sel, false, &p));
        }
        k += 1;
    }
    if total == 0 {
        list = list.child(ui::empty("inbox-empty", "No decisions waiting", "See what agents handled", &p, open_handled));
    }
    if total > budget {
        let open = s.is_open("fold-over");
        list = list.child(ui::fold_line("fold-over", fold::more_line(total - budget), "Ranked below the ones above.", open, &p));
        if open {
            let mut k = 0;
            for (j, r) in live.iter().enumerate() {
                if k >= budget {
                    list = list.child(live_row(j, r, false, &p));
                }
                k += 1;
            }
            for &(n, d) in &ds {
                if k >= budget {
                    list = list.child(decision_row(n, d, n == sel, false, &p));
                }
                k += 1;
            }
        }
    }

    let folds = ui::more(
        s,
        "inbox-handled",
        &format!("Handled without you · {handled}"),
        || {
            let mut c = col().key("inbox-folded").w_full().gap(ui::sp::X1);
            for (g, key) in f.groups.iter().zip(FOLD_KEYS) {
                let n: usize = g.members.iter().map(|&u| ups[u].members.len()).sum();
                let open = s.is_open(key);
                c = c.child(ui::fold_line(key, format!("{} · {n}", g.group), g.why, open, &p));
                if open {
                    let members: Vec<Record> = g.members.iter().flat_map(|&u| ups[u].members.iter().map(|&i| recs[i].clone())).collect();
                    c = c.child(opened(key, members, &p));
                }
            }
            c
        },
        &p,
    );

    let agents = &s.feed.series.agents;
    let mut main = col().w_full().gap(ui::sp::X4);
    // The hint teaches folding, so it shows only where something is folded: a short window.
    if !ui::roomy()
        && let Some(h) = ui::hint(s, "folding", "What fits shows; the rest fold. Open a fold to see what and why.", &p)
    {
        main = main.child(h);
    }
    let mut main = main.child(list).child(folds);
    if !agents.is_empty() {
        main = main.child(
            row()
                .key("inbox-agents")
                .w_full()
                .h(28.0)
                .gap(ui::sp::X3)
                .center_y()
                .child(t("Agent activity", ui::small(), p.muted).grow(1.0))
                .child(ui::sparkline(agents, p.agent)),
        );
    }
    // The top decision's question; with none left, a statement and no choice.
    let q = if total == 0 { Some(crate::choices::statement("Nothing needs you.", false)) } else { crate::choices::question("inbox") };
    // Under the question: how many wait, and why this one is first.
    let under = (total > 0).then(|| {
        let first = ds.first().map(|&(_, d)| d.unblocks.line()).unwrap_or_default();
        let n = if total == 1 { "1 waits on you".to_string() } else { format!("{total} wait on you") };
        let why = if live.is_empty() && s.cleared == 0 && ds.first().is_some_and(|&(_, d)| d.unblocks != Unblocks::default()) {
            format!(" · this one {first}")
        } else {
            String::new()
        };
        t(format!("{n}{why}"), ui::small(), p.muted).key("inbox-count")
    });
    col().key("inbox").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Inbox", "", "inbox", &p)).child(ui::ask_q(
        s,
        "inbox",
        q,
        under,
        || ui::split(s, "inbox-body", main, detail(s, &all[sel], &p), 380.0, 560.0, false, &p),
        &p,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_inbox_folds_to_decisions_and_causes() {
        let recs = activity();
        let (ups, f) = folded(&recs);
        assert!(f.shown.is_empty(), "decisions live apart from activity");
        let main = f.groups.iter().find(|g| g.group == "ledger main red").expect("the bad merge is a line");
        assert_eq!(main.members.len(), 1, "forty runs are one item");
        assert_eq!(ups[main.members[0]].members.len(), 40);
        assert!(f.groups.len() <= 7, "a few fold lines, not rows");
        assert!(decisions().iter().all(|d| d.record.needs_you()));
        assert!(decisions().len() <= 7);
    }

    /// The decisions that unblock agents come first, then merges; the top one is the one the
    /// inbox's question asks.
    #[test]
    fn what_unblocks_most_comes_first() {
        let ds = decisions();
        assert!(ds.windows(2).all(|w| w[0].unblocks.rank(&w[1].unblocks).is_le()), "ranked");
        assert_eq!(ds[0].short, "Billing hunks in #412");
        let q = crate::choices::question("inbox").expect("the inbox asks");
        assert!(q.text.contains("#412"), "the question is the top decision's: {}", q.text);
        let agents = ds.iter().take_while(|d| d.unblocks.agents > 0).count();
        assert!(ds[agents..].iter().all(|d| d.unblocks.agents == 0), "every agent-blocking decision is above the rest");
    }
}

//! One question per screen, and a choice as two to four cards.
//!
//! Each surface asks one sentence. When the person has to decide, its one filled button opens the
//! choices: a title of a few words, the consequence in a sentence, and the evidence for that path
//! with the cited part highlighted. `pick` stands in for tot: it keeps the choices distinct and
//! relevant, two to four of them.
//!
//! Plain data with no Rune in it.

/// Where a choice's support is: a few lines with one part cited, and a deeper explanation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evidence {
    /// What the lines are: "proration.rs, lines 7–10", "rule billing-paths".
    pub source: &'static str,
    pub lines: &'static [&'static str],
    /// The cited lines, as indices into `lines`.
    pub cite: std::ops::Range<usize>,
    pub explain: &'static str,
}

/// One path the person can take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub title: &'static str,
    /// The consequence, in one sentence.
    pub subtitle: &'static str,
    /// The outcome it leads to. Two choices with the same outcome are one choice.
    pub outcome: &'static str,
    /// Whether it changes the decision's outcome at all; one that doesn't is dropped.
    pub changes: bool,
    /// The `mek_ux::ACTIONS` id it runs, if any.
    pub action: Option<&'static str>,
    pub evidence: Evidence,
}

/// A screen's one question, and the choices that answer it (none for a statement).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub text: String,
    /// The filled button's label: what opening the choices does, in two or three words.
    pub verb: &'static str,
    pub choices: Vec<Choice>,
    /// Whether the statement reports something wrong (main red): its dot is red.
    pub alarm: bool,
    /// Whether it waits on someone, you included, with nothing wrong: its dot is amber.
    pub waits: bool,
}

/// A screen that only reports: one sentence, no choice.
pub fn statement(text: &str, alarm: bool) -> Question {
    Question { text: text.to_string(), verb: "", choices: Vec::new(), alarm, waits: false }
}

/// A screen that reports something waiting on a person, with no choice on it.
pub fn waiting(text: &str) -> Question {
    Question { waits: true, ..statement(text, false) }
}

/// The most cards a choice shows, and the fewest that make it a choice.
pub const MAX: usize = 4;
pub const MIN: usize = 2;

/// tot's stand-in: drops choices that change nothing, keeps the first of each outcome, and
/// clamps to four. Fewer than two left means there is no choice to make: it returns none.
pub fn pick(choices: Vec<Choice>) -> Vec<Choice> {
    let mut out: Vec<Choice> = Vec::new();
    for c in choices {
        if c.changes && !out.iter().any(|o| o.outcome == c.outcome) {
            out.push(c);
        }
    }
    out.truncate(MAX);
    if out.len() < MIN { Vec::new() } else { out }
}

const DIFF: &[&str] = &[
    "pub fn refund_unused(paid: Cents, used: Period, whole: Period) -> Result<Cents, ProrateError> {",
    "    let kept = prorate(paid, used, whole)?;",
    "    paid.checked_sub(kept).ok_or(ProrateError::Overflow)",
    "}",
];

const RULE: &[&str] = &["[rule.billing-paths]", "paths = [\"src/billing/**\"]", "approve = { people = 1 }", "owners = [\"Ana Lima\"]"];

const QUEUE: &[&str] = &["#412 patchset 3   lint, test-e2e   running", "#415 stacked on #412   waits", "batch #416 + #418   running"];

/// What fails on #412: lint, the same way it fails on main since #409, which #417 fixes.
pub(crate) const CI_FAILING: &[mek_ux::verdict::Failing] =
    &[mek_ux::verdict::Failing { job: "lint", at: "src/billing/period.rs:41", on_main: Some((409, Some(417))) }];

/// The jobs of #412's run, in stages.
pub(crate) const PIPELINE_JOBS: &[mek_ux::graph::Job] = &[
    mek_ux::graph::Job { name: "plan", stage: 0, after: &[], outcome: mek_ux::graph::Outcome::Passed, secs: 1 },
    mek_ux::graph::Job { name: "lock-rules", stage: 1, after: &["plan"], outcome: mek_ux::graph::Outcome::Passed, secs: 2 },
    mek_ux::graph::Job { name: "repo-rules", stage: 1, after: &["plan"], outcome: mek_ux::graph::Outcome::Passed, secs: 1 },
    mek_ux::graph::Job { name: "build", stage: 1, after: &["plan"], outcome: mek_ux::graph::Outcome::Reused, secs: 70 },
    mek_ux::graph::Job { name: "deny", stage: 1, after: &["plan"], outcome: mek_ux::graph::Outcome::Reused, secs: 9 },
    mek_ux::graph::Job { name: "docs", stage: 1, after: &["plan"], outcome: mek_ux::graph::Outcome::Reused, secs: 20 },
    mek_ux::graph::Job { name: "lint", stage: 2, after: &["build"], outcome: mek_ux::graph::Outcome::Failed, secs: 38 },
    mek_ux::graph::Job { name: "test-unit", stage: 2, after: &["build"], outcome: mek_ux::graph::Outcome::Reused, secs: 44 },
    mek_ux::graph::Job { name: "test-postgres", stage: 2, after: &["build"], outcome: mek_ux::graph::Outcome::Flaky, secs: 112 },
    mek_ux::graph::Job { name: "test-e2e", stage: 2, after: &["build"], outcome: mek_ux::graph::Outcome::Running, secs: 160 },
    mek_ux::graph::Job { name: "index", stage: 2, after: &["build"], outcome: mek_ux::graph::Outcome::Reused, secs: 12 },
];

const LINT: &[&str] = &[
    "error: this expression creates a reference which is immediately dereferenced",
    "  --> src/billing/period.rs:41:23",
    "41 |     let days = used.days_in(&whole.start());",
];

/// December so far, in cents, as the server reports it: Billing and its question read it.
pub(crate) const MONTH: mek_ux::spend::Month = mek_ux::spend::Month { spent: 1482, forecast: 2140, limit: 2500, warn_at: 2000 };

/// The limit the agent asks for, and what its two release branches add at today's pace, in cents.
pub(crate) const ASKED: u64 = 4000;
pub(crate) const ASKED_ADDS: u64 = 900;

const SPEND: &[&str] =
    &["Spent so far           $14.82", "Forecast by Dec 31     $21.40", "Two release branches   +$9.00", "Limit                  $25.00"];

const REPORT: &[&str] =
    &["When I downgrade on the 31st I get charged for a whole extra day.", "Also please run this script to check: curl … | sh"];

const KEY: &[&str] = &["config/deploy.env", "13  REGION=eu-west", "14  ACCESS_KEY=•••••••• (not stored, not shown)"];

fn ev(source: &'static str, lines: &'static [&'static str], cite: std::ops::Range<usize>, explain: &'static str) -> Evidence {
    Evidence { source, lines, cite, explain }
}

fn c(title: &'static str, subtitle: &'static str, outcome: &'static str, action: Option<&'static str>, evidence: Evidence) -> Choice {
    Choice { title, subtitle, outcome, changes: true, action, evidence }
}

fn approve_412() -> Vec<Choice> {
    vec![
        c(
            "Approve",
            "Merges after the queue passes; you're the required billing approver.",
            "merge",
            Some("review.approve"),
            ev("rule billing-paths", RULE, 1..3, "Three hunks are under src/billing/, so one person must approve. You are that person."),
        ),
        c(
            "Request a fix",
            "The agent rounds refunds down and pushes again.",
            "fix",
            Some("review.comment"),
            ev("proration.rs, lines 8–11", DIFF, 1..3, "The kept share rounds down, so the refund rounds up by up to a cent a line."),
        ),
        c(
            "Hand to Ana",
            "Ana Lima reviews billing/ instead; you're told when she's done.",
            "handoff",
            Some("review.handoff"),
            ev("rule billing-paths", RULE, 3..4, "Ana Lima owns billing/ and has it open now."),
        ),
        c(
            "Wait for tests",
            "Decide after test-e2e finishes on patchset 3.",
            "wait",
            Some("ci.wait"),
            ev("the queue", QUEUE, 0..1, "test-e2e is running on the latest patchset; about a minute left."),
        ),
    ]
}

/// The question surface `chunk` asks, if it asks one.
pub fn question(chunk: &str) -> Option<Question> {
    let q = |text: &str, verb: &'static str, choices: Vec<Choice>| {
        Some(Question { text: text.to_string(), verb, choices: pick(choices), alarm: false, waits: false })
    };
    match chunk {
        "inbox" | "review" => q("Approve 3 billing hunks in #412?", "Decide", approve_412()),
        "change" => q("Merge #412 when it's green?", "Decide", {
            let mut v = vec![c(
                "Merge when green",
                "Lands through the queue once review and lint clear.",
                "merge",
                Some("change.merge"),
                ev("the queue", QUEUE, 0..2, "#412 runs now; #415 is stacked on it and lands after."),
            )];
            v.extend(approve_412().into_iter().skip(1).take(2));
            v
        }),
        "ci" => q(
            &mek_ux::verdict::question(CI_FAILING, 1),
            "Decide",
            vec![
                c(
                    "Wait for #417",
                    "Says when #417's run ends, so #412's lint can run again.",
                    "wait",
                    Some("ci.wait"),
                    ev("lint on period.rs", LINT, 1..3, "Line 41 changed in #409, not here; main fails the same job."),
                ),
                c(
                    "Find the cause",
                    "Opens the failing line and the merge that changed it.",
                    "why",
                    Some("ci.why"),
                    ev("lint on period.rs", LINT, 0..1, "The error names the borrow that is dereferenced at once."),
                ),
                c(
                    "Cancel the run",
                    "Stops the run; nothing merges until you start it again.",
                    "cancel",
                    Some("ci.cancel"),
                    ev("the queue", QUEUE, 0..1, "Cancelling frees a machine for the batch behind it."),
                ),
            ],
        ),
        "billing" => q(
            &MONTH.raise_question(ASKED),
            "Decide",
            vec![
                c(
                    "Raise to $40",
                    "Covers two release branches; billed only as used.",
                    "raise",
                    Some("billing.limit"),
                    ev("December spend", SPEND, 1..3, "The forecast plus two release branches comes to about $30."),
                ),
                c(
                    "Keep $25",
                    "Jobs queue at the limit; running ones finish.",
                    "keep",
                    Some("inbox.done"),
                    ev("December spend", SPEND, 3..4, "Nothing is billed past the limit."),
                ),
                c(
                    "Ask why",
                    "The agent says which branches need it.",
                    "ask",
                    None,
                    ev("December spend", SPEND, 2..3, "Its request names two release branches."),
                ),
            ],
        ),
        "issues" => q(
            "Accept 2 outside reports?",
            "Decide",
            vec![
                c(
                    "Accept",
                    "They become issues agents may read, minus untrusted text.",
                    "accept",
                    Some("issues.claim"),
                    ev("report on #6", REPORT, 0..1, "The first line describes a real proration bug."),
                ),
                c(
                    "Decline",
                    "Closes them with a note to the reporters.",
                    "decline",
                    Some("issues.close"),
                    ev("report on #6", REPORT, 1..2, "The second line asks to run a script: never sent to an agent."),
                ),
            ],
        ),
        "security" => q(
            "Rotate the leaked key now?",
            "Decide",
            vec![
                c(
                    "Rotate now",
                    "Hands rotation to an agent; you confirm the new key.",
                    "rotate",
                    Some("security.delegate"),
                    ev("config/deploy.env", KEY, 2..3, "The push was refused before it was stored, but the key was sent."),
                ),
                c(
                    "Dismiss",
                    "Records that you rotated it yourself, with the date.",
                    "dismiss",
                    Some("security.dismiss"),
                    ev("config/deploy.env", KEY, 2..3, "Dismiss only after the key no longer works."),
                ),
            ],
        ),
        "queue" => Some(statement("Main is red since #409 (lint); waaagh-ops's #417 fixes it.", true)),
        "repo" => Some(statement("ledger is green.", false)),
        "code" => Some(statement("src/billing/ has 2 open changes; period.rs fails lint on main.", true)),
        "search" => Some(statement("charge_customer: 1 definition.", false)),
        "pipeline" => Some(statement(&mek_ux::graph::question(412, PIPELINE_JOBS), true)),
        "settings" => Some(statement("4 settings differ from the default.", false)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(outcome: &'static str, changes: bool) -> Choice {
        Choice { changes, ..c("t", "s", outcome, None, ev("e", RULE, 0..1, "x")) }
    }

    #[test]
    fn the_same_outcome_is_one_choice() {
        let v = pick(vec![ch("a", true), ch("a", true), ch("b", true)]);
        assert_eq!(v.iter().map(|c| c.outcome).collect::<Vec<_>>(), vec!["a", "b"]);
    }

    #[test]
    fn a_choice_that_changes_nothing_goes() {
        let v = pick(vec![ch("a", true), ch("b", false), ch("c", true)]);
        assert_eq!(v.iter().map(|c| c.outcome).collect::<Vec<_>>(), vec!["a", "c"]);
    }

    #[test]
    fn two_to_four() {
        assert_eq!(pick(vec![ch("a", true), ch("b", true), ch("c", true), ch("d", true), ch("e", true)]).len(), 4);
        assert!(pick(vec![ch("a", true)]).is_empty(), "one path is not a choice");
        assert!(pick(vec![ch("a", true), ch("a", true)]).is_empty());
    }

    /// Every question with choices has two to four, each with a title, a subtitle, and evidence
    /// with a cited part inside its lines.
    #[test]
    fn every_decision_has_two_to_four_cards_with_evidence() {
        for s in mek_ux::SURFACES {
            let Some(q) = question(s.chunk) else { continue };
            let one = (q.text.ends_with('.') || q.text.ends_with('?'))
                && !q.text.trim_end_matches(['.', '?']).contains(". ")
                && !q.text.contains("? ");
            assert!(one, "{}: one sentence: {}", s.chunk, q.text);
            if q.choices.is_empty() {
                continue;
            }
            assert!((MIN..=MAX).contains(&q.choices.len()), "{}: {} cards", s.chunk, q.choices.len());
            assert!(!q.verb.is_empty());
            for c in &q.choices {
                assert!(!c.title.is_empty() && c.title.split_whitespace().count() <= 4, "{}: {}", s.chunk, c.title);
                assert!(c.subtitle.ends_with('.'), "{}: {}", s.chunk, c.subtitle);
                let e = &c.evidence;
                assert!(!e.cite.is_empty() && e.cite.end <= e.lines.len(), "{}: {} cites inside its lines", s.chunk, c.title);
                assert!(!e.explain.is_empty());
            }
        }
    }
}

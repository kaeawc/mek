use super::*;
use crate::answer::Answer;
use crate::fake::script::{Script, context};
use crate::table::{Limits, OPERATIONS};
use serde_json::{Value, json};
use std::sync::Arc;

const NOW: u64 = 1_700_000_000;

fn repo(name: &str) -> Repository {
    Repository::parse(name).expect("a repository")
}

/// Asks at `now` to change `run` of `name`, as a tool does.
fn ask(writes: &Writes, now: u64, name: &str, run: u64) -> Result<(), String> {
    writes.one_more(now, &repo(name), run, true).map_err(|e| {
        assert_eq!((e.code(), e.exit()), ("too_often", 6));
        e.to_string()
    })
}

#[test]
fn one_run_is_changed_three_times_a_day() {
    let writes = Writes::default();
    for minutes in [0, 10, 20] {
        assert_eq!(ask(&writes, NOW + minutes * 60, "o/r", 7), Ok(()));
    }
    // Its number is its own in every repository, so another name for the repository doesn't help.
    for name in ["o/r", "renamed/r"] {
        assert_eq!(
            ask(&writes, NOW + 7_200, name, 7).expect_err("the fourth"),
            "an agent may rerun or cancel one run at most 3 times in 24h; try again at 22:13 UTC, in 22h. A person can do it now"
        );
    }
    assert_eq!(ask(&writes, NOW + 7_200, "o/r", 8), Ok(()), "another run");
    assert!(ask(&writes, NOW + 24 * HOUR - 1, "o/r", 7).is_err());
    assert_eq!(ask(&writes, NOW + 24 * HOUR, "o/r", 7), Ok(()), "the first one is a day old");
    assert!(ask(&writes, NOW + 24 * HOUR, "o/r", 7).is_err(), "the second one isn't");
}

#[test]
fn a_repository_and_all_together_have_a_limit_an_hour() {
    let writes = Writes::default();
    for run in 0..10 {
        assert_eq!(ask(&writes, NOW, if run % 2 == 0 { "o/r" } else { "O/R" }, run), Ok(()));
    }
    let full = ask(&writes, NOW + 60, "o/R", 99).expect_err("the eleventh");
    assert!(
        full.starts_with("an agent may rerun or cancel the runs of one repository at most 10 times in 60m; try again at 23:13"),
        "{full}"
    );
    for run in 100..110 {
        assert_eq!(ask(&writes, NOW + 120, "o/other", run), Ok(()));
    }
    let full = ask(&writes, NOW + 180, "o/third", 200).expect_err("the twenty-first");
    assert!(full.starts_with("an agent may rerun or cancel all runs together at most 20 times in 60m"), "{full}");
    assert_eq!(ask(&writes, NOW + HOUR, "o/third", 200), Ok(()));
}

#[test]
fn a_clock_that_goes_back_lifts_no_limit() {
    let writes = Writes::default();
    for _ in 0..3 {
        assert_eq!(ask(&writes, NOW, "o/r", 7), Ok(()));
    }
    assert!(ask(&writes, NOW - 7 * 24 * HOUR, "o/r", 7).is_err() && ask(&writes, 0, "o/r", 7).is_err());
}

mod props {
    use super::*;
    use tear_pbt::prelude::*;
    use tear_pbt::property;

    /// Whatever is asked for and when, no limit is ever exceeded, and the time an answer names is the
    /// first at which the same wish is allowed.
    #[test]
    fn no_limit_is_exceeded_and_the_time_named_is_right() {
        let wishes = gens::vec(gens::u64_range(0..=24_059), 0..=80);
        property((wishes,), |_cx, (wishes,): (Vec<u64>,)| {
            let writes = Writes::default();
            let mut now = NOW;
            let mut done: Vec<Change> = Vec::new();
            for wish in wishes {
                // Up to 200 seconds later, one of 3 repositories and one of 40 runs.
                now += wish / 120;
                let (name, run) = (repo(&format!("o/{}", wish % 3)), wish / 3 % 40);
                match writes.one_more(now, &name, run, true) {
                    Ok(()) => done.push(Change { at: now, repo: name.to_string(), run }),
                    Err(Error::TooOften { at, .. }) => {
                        prop_assert!(at > now, "{at} isn't after {now}");
                        prop_assert!(writes.one_more(at - 1, &name, run, false).is_err(), "allowed before {at}");
                        prop_assert!(writes.one_more(at, &name, run, false).is_ok(), "still refused at {at}");
                    }
                    Err(other) => panic!("{other}"),
                }
            }
            for limit in LIMITS {
                for (n, first) in done.iter().enumerate() {
                    let same = done[n..].iter().filter(|c| (limit.same)(c, first) && c.at < first.at + limit.within).count();
                    prop_assert!(same <= limit.times, "{} {same} times", limit.of);
                }
            }
        })
        .check();
    }
}

struct Told {
    answer: Result<Answer, Error>,
    sent: Vec<String>,
    sleeps: Vec<u64>,
    writes: Option<Arc<Writes>>,
}

/// Calls a tool with `writes`, so as an agent, or as a person without.
async fn call(tool: &str, params: Value, script: Script, writes: Option<Arc<Writes>>) -> Told {
    let changes = script.changes.clone();
    let (mut ctx, sleeps) = context(script, Limits::TOOL);
    ctx.writes = writes;
    let operation = OPERATIONS.iter().find(|o| o.tool() == tool).expect(tool);
    let answer = operation.call(&ctx, params.as_object().cloned().expect("an object")).await;
    Told { answer, sent: lock(&changes).clone(), sleeps: lock(&sleeps).clone(), writes: ctx.writes }
}

fn looks(states: &[State], attempt: u64) -> Script {
    Script { looks: Mutex::new(states.iter().map(|state| Ok(*state)).collect()), attempt: Some(attempt), ..Default::default() }
}

fn json(told: &Told) -> Value {
    serde_json::to_value(told.answer.as_ref().expect("an answer")).expect("json")
}

#[tokio::test]
async fn a_rerun_is_shown_once_the_host_shows_it() {
    let script = looks(&[State::Failed, State::Failed, State::Queued], 2);
    // Its first look after the request still shows the old attempt, as GitHub can.
    let told = call("run_rerun", json!({"run": 7, "failed": true}), script, None).await;
    let url = "https://github.com/o/r/actions/runs/1";
    assert_eq!(json(&told), json!({"run": 7, "attempt": 2, "state": "queued", "url": url, "note": null}));
    assert_eq!((told.sent, told.sleeps), (vec!["rerun o/r 7 failed".to_owned()], vec![2]));
    let answer = told.answer.expect("an answer");
    assert_eq!((answer.text(0), answer.exit()), (format!("Asked for a rerun. Attempt 2: queued\n  {url}\n"), 0));

    let told = call("run_rerun", json!({"run": 7}), looks(&[State::Failed], 1), None).await;
    assert_eq!((json(&told)["note"].as_str().map(|n| n.contains("doesn't show the new attempt yet")), told.sleeps.len()), (Some(true), 4));
    assert_eq!(told.sent, ["rerun o/r 7"], "asked for once");
}

#[tokio::test]
async fn a_cancelled_run_may_take_a_while_to_end() {
    let told = call("run_cancel", json!({"run": 7, "repo": "a/b"}), looks(&[State::Running, State::Cancelled], 1), None).await;
    assert_eq!(
        (json(&told)["state"].as_str(), &json(&told)["note"], told.sent.clone()),
        (Some("cancelled"), &Value::Null, vec!["cancel a/b 7".into()])
    );
    let told = call("run_cancel", json!({"run": 7}), looks(&[State::Running], 1), None).await;
    assert_eq!((json(&told)["state"].as_str(), json(&told)["note"].is_string(), told.sleeps.len()), (Some("running"), true, 4));
}

#[tokio::test]
async fn a_look_that_fails_afterwards_is_no_error() {
    let down = Err(Error::Status { what: "reading the run", host: "github.com".into(), status: 502 });
    let script = Script { looks: Mutex::new([Ok(State::Running), down].into()), ..Default::default() };
    let told = call("run_cancel", json!({"run": 7}), script, None).await;
    assert_eq!((json(&told)["state"].as_str(), told.sent.len()), (Some("running"), 1));
}

#[tokio::test]
async fn a_run_in_the_wrong_state_is_left_alone_and_doesnt_count() {
    for (tool, params, state, says) in [
        ("run_rerun", json!({"run": 7}), State::Running, "only a finished run can start again; this one: running"),
        ("run_rerun", json!({"run": 7, "failed": true}), State::Passed, "only a run with a failed job can repeat those; this one: passed"),
        (
            "run_rerun",
            json!({"run": 7, "failed": true}),
            State::Skipped,
            "only a run with a failed job can repeat those; this one: skipped",
        ),
        ("run_cancel", json!({"run": 7}), State::Failed, "only a run that isn't finished can be cancelled; this one: failed"),
    ] {
        let told = call(tool, params, looks(&[state], 1), Some(Arc::default())).await;
        let error = told.answer.expect_err(says);
        assert_eq!((error.to_string().as_str(), error.exit(), told.sent), (says, 9, vec![]));
        assert!(told.writes.is_some_and(|writes| lock(&writes.0).is_empty()));
    }
    for (tool, state) in
        [("run_rerun", State::Blocked), ("run_rerun", State::Passed), ("run_cancel", State::Unknown), ("run_cancel", State::Blocked)]
    {
        let told = call(tool, json!({"run": 7}), looks(&[state], 1), None).await;
        assert_eq!(told.sent.len(), 1, "the host decides: {tool} {state:?}");
    }
}

/// A failed request counts: it may have done its work. A person has neither limit.
#[tokio::test]
async fn an_agent_is_limited_and_a_person_isnt() {
    let refused = || Script {
        refuses: Some(Error::Unsure { what: "starting the run again", host: "github.com".into() }),
        ..looks(&[State::Failed], 1)
    };
    let writes = Arc::new(Writes::default());
    for _ in 0..3 {
        let told = call("run_rerun", json!({"run": 7}), refused(), Some(writes.clone())).await;
        assert_eq!((told.answer.expect_err("unsure").code(), told.sent.len()), ("unsure", 1));
    }
    for (tool, state) in [("run_rerun", State::Failed), ("run_cancel", State::Running)] {
        let told = call(tool, json!({"run": 7}), looks(&[state], 1), Some(writes.clone())).await;
        assert_eq!((told.answer.expect_err("the fourth").code(), told.sent.len()), ("too_often", 0), "they count together");
    }

    let told = call("run_rerun", json!({"run": 8}), looks(&[State::Failed], ATTEMPTS), Some(writes.clone())).await;
    let error = told.answer.expect_err("worn out");
    assert_eq!((error.code(), error.exit(), told.sent.len()), ("too_many_attempts", 6, 0));
    let told = call("run_cancel", json!({"run": 8}), looks(&[State::Running], ATTEMPTS), Some(writes)).await;
    assert_eq!(told.sent.len(), 1, "stopping is always sensible");

    for _ in 0..30 {
        let told = call("run_rerun", json!({"run": 7}), looks(&[State::Failed], ATTEMPTS + 1), None).await;
        assert_eq!(told.sent.len(), 1);
    }
}

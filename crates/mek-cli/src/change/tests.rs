use super::*;
use crate::answer::Answer;
use crate::fake::script::{Jump, Script, context};
use crate::fake::{Around, FakeServer, Reply};
use crate::model::{Quota, State};
use crate::table::{Limits, OPERATIONS};
use crate::{Budget, GitHub, Host, Token};
use mek_core::clock::{Fake, lock};
use mek_testkit::Scratch;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const NOW: u64 = 1_700_000_000;

/// A change of `run` in `name` on github.com at `now`.
fn wish(now: u64, name: &str, run: u64) -> Change {
    Change::new(now, "github.com", &Repository::parse(name).expect("a repository"), run)
}

/// Asks for it as a tool does, and counts it.
fn ask(changes: &mut Vec<Change>, now: u64, name: &str, run: u64) -> Result<(), String> {
    judge(changes, wish(now, name, run), true).0.map_err(|e| {
        assert_eq!((e.code(), e.exit()), ("too_often", 6));
        e.to_string()
    })
}

#[test]
fn one_run_is_changed_three_times_a_day() {
    let mut changes = Vec::new();
    for minutes in [0, 10, 20] {
        assert_eq!(ask(&mut changes, NOW + minutes * 60, "o/r", 7), Ok(()));
    }
    // Its number is its own in every repository, so another name for the repository doesn't help.
    for name in ["o/r", "renamed/r"] {
        assert_eq!(
            ask(&mut changes, NOW + 7_200, name, 7).expect_err("the fourth"),
            "an agent or a script may rerun or cancel one run at most 3 times in 24h; try again at 22:13 UTC, in 22h"
        );
    }
    assert_eq!(ask(&mut changes, NOW + 7_200, "o/r", 8), Ok(()), "another run");
    assert!(ask(&mut changes, NOW + 24 * HOUR - 1, "o/r", 7).is_err());
    assert_eq!(ask(&mut changes, NOW + 24 * HOUR, "o/r", 7), Ok(()), "the first one is a day old");
    assert!(ask(&mut changes, NOW + 24 * HOUR, "o/r", 7).is_err(), "the second one isn't");
}

#[test]
fn a_repository_and_all_together_have_a_limit_an_hour() {
    let mut changes = Vec::new();
    for run in 0..10 {
        assert_eq!(ask(&mut changes, NOW, if run % 2 == 0 { "o/r" } else { "O/R" }, run), Ok(()));
    }
    let full = ask(&mut changes, NOW + 60, "o/R", 99).expect_err("the eleventh");
    assert!(
        full.starts_with("an agent or a script may rerun or cancel the runs of one repository at most 10 times in 60m; try again at 23:13"),
        "{full}"
    );
    let elsewhere = Change::new(NOW + 60, "git.example.com", &Repository::parse("o/r").expect("a repository"), 99);
    assert_eq!(judge(&mut changes.clone(), elsewhere, false).0, Ok(()), "another host's repository of that name");
    for run in 100..110 {
        assert_eq!(ask(&mut changes, NOW + 120, "o/other", run), Ok(()));
    }
    let full = ask(&mut changes, NOW + 180, "o/third", 200).expect_err("the twenty-first");
    assert!(full.starts_with("an agent or a script may rerun or cancel all runs together at most 20 times in 60m"), "{full}");
    assert_eq!(ask(&mut changes, NOW + HOUR, "o/third", 200), Ok(()));
}

#[test]
fn a_users_servers_share_one_file() {
    let home = || Around::default().var("HOME", "/home/me");
    for (os, around, dir) in [
        ("linux", home(), "/home/me/.local/state/mek"),
        ("linux", home().var("XDG_STATE_HOME", "/state"), "/state/mek"),
        ("freebsd", home().var("XDG_STATE_HOME", "relative"), "/home/me/.local/state/mek"),
        ("macos", home().var("XDG_STATE_HOME", "/state"), "/home/me/Library/Application Support/mek"),
    ] {
        assert_eq!(state_dir(os, &around), Some(PathBuf::from(dir)), "{os}");
    }
    for (os, around) in [("linux", Around::default()), ("macos", Around::default().var("HOME", "here")), ("windows", home())] {
        assert_eq!(state_dir(os, &around), None, "{os}");
    }
}

/// The count of the server whose file is in `dir`.
fn counted_in(dir: &Path) -> Writes {
    Writes { file: Some(dir.join("state/mek/agent-changes")) }
}

/// Sleeps by moving a clock that nobody looks at.
fn sleeper() -> Jump {
    Jump(Fake::default(), Arc::default())
}

async fn change_at(writes: &Writes, now: u64, run: u64) -> Result<(), Error> {
    writes.one_more(wish(now, "o/r", run), true, &sleeper()).await
}

#[tokio::test]
async fn two_servers_and_a_restarted_one_count_together() {
    let dir = Scratch::new("changes");
    let (one, two) = (counted_in(&dir), counted_in(&dir));
    for server in [&one, &two, &one] {
        assert_eq!(change_at(server, NOW, 7).await, Ok(()));
    }
    drop(one);
    for server in [&two, &counted_in(&dir)] {
        assert_eq!(change_at(server, NOW + 60, 7).await.expect_err("the fourth").code(), "too_often");
    }
    let text = std::fs::read_to_string(two.file.as_deref().expect("a path")).expect("the file");
    assert_eq!(text, "1700000000 7 c78b735a34286f8e\n".repeat(3), "times and numbers, and the same in every version");
}

#[tokio::test]
async fn a_clock_that_goes_back_lifts_no_limit_and_locks_nobody_out() {
    let dir = Scratch::new("changes");
    let week = 7 * 24 * HOUR;
    for _ in 0..3 {
        assert_eq!(change_at(&counted_in(&dir), NOW + week, 7).await, Ok(()));
    }
    // Now they count from here, not from the time of the clock that was ahead.
    let refused = change_at(&counted_in(&dir), NOW, 7).await.expect_err("back a week");
    assert!(matches!(refused, Error::TooOften { at, .. } if at == NOW + 24 * HOUR), "{refused}");
    assert!(change_at(&counted_in(&dir), NOW + 24 * HOUR - 1, 7).await.is_err());
    assert_eq!(change_at(&counted_in(&dir), NOW + 24 * HOUR, 7).await, Ok(()));
}

/// Asks for a change when nothing can be counted: nothing is sent, and reading works.
async fn refuses(writes: Writes, why: &str) {
    let told = call("run_rerun", json!({"run": 7, "attempt": 1}), looks(&[State::Failed], 1), Some(Arc::new(writes))).await;
    let error = told.answer.expect_err(why);
    assert_eq!((error.code(), error.exit(), told.sent), ("uncounted", 6, vec![]));
    let text = error.to_string();
    assert!(text.starts_with("an agent or a script may rerun or cancel only what mek can count") && text.contains(why), "{text}");
    let told = call("run_view", json!({"run": 7}), looks(&[State::Failed], 1), told.writes).await;
    assert!(told.answer.is_ok());
}

#[tokio::test]
async fn a_file_that_mek_didnt_write_allows_nothing() {
    let good = wish(NOW, "o/r", 7).line();
    let dir = Scratch::new("changes");
    let path = dir.join("state/mek/agent-changes");
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
    for bad in [
        b"{}".to_vec(),
        b"\n".to_vec(),
        b"\xff\xfe".to_vec(),
        vec![0; 64],
        good.trim_end().into(),
        good[..good.len() - 2].into(),
        format!("{good}{good}x").into(),
        format!("{good}\n").into(),
        format!("+{good}").into(),
        good.replace(' ', "  ").into(),
        good.repeat(40_000).into(),
    ] {
        std::fs::write(&path, &bad).expect("write");
        refuses(counted_in(&dir), "agent-changes: it holds something that mek didn't write").await;
        assert_eq!(std::fs::read(&path).expect("read"), bad, "left for a person to look at");
    }
}

#[tokio::test]
async fn a_file_that_cant_be_used_allows_nothing() {
    refuses(Writes { file: None }, "no home directory is set").await;

    let dir = Scratch::new("changes");
    std::fs::write(dir.join("state"), "").expect("write");
    refuses(counted_in(&dir), "state/mek/agent-changes: ").await;

    let dir = Scratch::new("changes");
    std::fs::create_dir_all(dir.join("state/mek/agent-changes")).expect("mkdir");
    refuses(counted_in(&dir), "state/mek/agent-changes: ").await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_directory_that_cant_be_written_allows_nothing() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = Scratch::new("changes");
    let state = dir.join("state");
    std::fs::create_dir(&state).expect("mkdir");
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o555)).expect("chmod");
    // Root may write all the same.
    if std::fs::write(state.join("probe"), "").is_err() {
        refuses(counted_in(&dir), "Permission denied").await;
    }
}

#[tokio::test]
async fn a_file_that_stays_locked_allows_nothing() {
    let dir = Scratch::new("changes");
    let writes = counted_in(&dir);
    let held = locked(writes.file.as_deref().expect("a path")).expect("opened").expect("locked");
    let sleeper = sleeper();
    let refused = writes.one_more(wish(NOW, "o/r", 7), true, &sleeper).await.expect_err("locked");
    assert!(refused.to_string().contains("another program keeps it locked"), "{refused}");
    assert_eq!(lock(&sleeper.1).len(), TRIES - 1);
    drop(held);
    assert_eq!(change_at(&writes, NOW, 7).await, Ok(()));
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
            let mut changes = Vec::new();
            let mut now = NOW;
            let mut done: Vec<Change> = Vec::new();
            for one in wishes {
                // Up to 200 seconds later, one of 3 repositories and one of 40 runs.
                now += one / 120;
                let new = wish(now, &format!("o/{}", one % 3), one / 3 % 40);
                match judge(&mut changes, new, true).0 {
                    Ok(()) => done.push(new),
                    Err(Error::TooOften { at, .. }) => {
                        prop_assert!(at > now, "{at} isn't after {now}");
                        let asked = |at| judge(&mut changes.clone(), Change { at, ..new }, false).0;
                        prop_assert!(asked(at - 1).is_err(), "allowed before {at}");
                        prop_assert!(asked(at).is_ok(), "still refused at {at}");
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

    #[test]
    fn a_line_is_read_as_it_was_written() {
        property((gens::vec(gens::u64_range(0..=u64::MAX), 3..=3),), |_cx, (n,): (Vec<u64>,)| {
            let change = Change { at: n[0], run: n[1], repo: n[2] };
            prop_assert!(Change::parse(change.line().trim_end()) == Some(change), "{change:?}");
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
    assert_eq!(
        json(&told),
        json!({
            "repository": "o/r", "workflow": "CI", "event": "push", "branch": "main",
            "run": 7, "attempt": 2, "state": "queued", "url": url, "note": null,
        })
    );
    assert_eq!((told.sent, told.sleeps), (vec!["rerun o/r 7 failed".to_owned()], vec![2]));
    let answer = told.answer.expect("an answer");
    assert_eq!((answer.text(0), answer.exit()), (format!("Asked for a rerun. Attempt 2: queued\n  CI, push on main in o/r\n  {url}\n"), 0));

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
        ("run_rerun", json!({"run": 7, "attempt": 1}), State::Running, "only a finished run can start again; this one: running"),
        (
            "run_rerun",
            json!({"run": 7, "attempt": 1, "failed": true}),
            State::Passed,
            "only a run with a failed job can repeat those; this one: passed",
        ),
        (
            "run_rerun",
            json!({"run": 7, "attempt": 1, "failed": true}),
            State::Skipped,
            "only a run with a failed job can repeat those; this one: skipped",
        ),
        ("run_cancel", json!({"run": 7, "attempt": 1}), State::Failed, "only a run that isn't finished can be cancelled; this one: failed"),
    ] {
        let dir = Scratch::new("changes");
        let told = call(tool, params, looks(&[state], 1), Some(Arc::new(counted_in(&dir)))).await;
        let error = told.answer.expect_err(says);
        assert_eq!((error.to_string().as_str(), error.exit(), told.sent), (says, 9, vec![]));
        assert_eq!(std::fs::read_to_string(dir.join("state/mek/agent-changes")).expect("the file"), "");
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
    let dir = Scratch::new("changes");
    let writes = Arc::new(counted_in(&dir));
    for _ in 0..3 {
        let told = call("run_rerun", json!({"run": 7, "attempt": 1}), refused(), Some(writes.clone())).await;
        assert_eq!((told.answer.expect_err("unsure").code(), told.sent.len()), ("unsure", 1));
    }
    for (tool, state) in [("run_rerun", State::Failed), ("run_cancel", State::Running)] {
        let told = call(tool, json!({"run": 7, "attempt": 1}), looks(&[state], 1), Some(writes.clone())).await;
        assert_eq!((told.answer.expect_err("the fourth").code(), told.sent.len()), ("too_often", 0), "they count together");
    }

    let told = call("run_rerun", json!({"run": 8, "attempt": ATTEMPTS}), looks(&[State::Failed], ATTEMPTS), Some(writes.clone())).await;
    let error = told.answer.expect_err("worn out");
    assert_eq!((error.code(), error.exit(), told.sent.len()), ("too_many_attempts", 6, 0));
    let told = call("run_cancel", json!({"run": 8, "attempt": ATTEMPTS}), looks(&[State::Running], ATTEMPTS), Some(writes)).await;
    assert_eq!(told.sent.len(), 1, "stopping is always sensible");

    for _ in 0..30 {
        let told = call("run_rerun", json!({"run": 7}), looks(&[State::Failed], ATTEMPTS + 1), None).await;
        assert_eq!(told.sent.len(), 1);
    }
}

/// Somebody started the run again after the agent had looked: what it meant has ended, and what runs now
/// isn't its to stop.
#[tokio::test]
async fn another_attempt_than_the_one_looked_at_is_left_alone() {
    let dir = Scratch::new("changes");
    let writes = || Some(Arc::new(counted_in(&dir)));
    for (tool, state) in [("run_cancel", State::Running), ("run_rerun", State::Failed)] {
        // A person who names one means it too.
        for who in [writes(), None] {
            let told = call(tool, json!({"run": 7, "attempt": 1}), looks(&[state], 2), who).await;
            let error = told.answer.expect_err("another attempt");
            assert_eq!((error.code(), error.exit(), told.sent), ("other_attempt", 9, vec![]));
            assert!(error.to_string().starts_with("this is about attempt 1, but the run is at attempt 2"), "{error}");
        }
        let told = call(tool, json!({"run": 7}), looks(&[state], 2), writes()).await;
        assert!(told.answer.expect_err("which one?").to_string().starts_with("parameter `attempt`: missing"));
        let told = call(tool, json!({"run": 7, "attempt": 2}), looks(&[state], 2), writes()).await;
        assert_eq!(told.sent.len(), 1);
    }
}

/// What GitHub has left for this context, and all reads spent.
fn spent(script: Script, remaining: u64, dir: &Scratch) -> Context {
    let quota = Some(Quota { remaining, limit: Some(5_000), resets: NOW + 3_000 });
    let (mut ctx, _) = context(Script { quota, ..script }, Limits::TOOL);
    let budget = Budget::new(ctx.clock.clone());
    (0..1_000).for_each(|_| budget.spend());
    (ctx.budget, ctx.writes) = (Some(Arc::new(budget)), Some(Arc::new(counted_in(dir))));
    ctx
}

async fn cancel(ctx: &Context) -> Result<Answer, Error> {
    let operation = OPERATIONS.iter().find(|o| o.tool() == "run_cancel").expect("run_cancel");
    operation.call(ctx, json!({"run": 7, "attempt": 1}).as_object().cloned().expect("an object")).await
}

#[tokio::test]
async fn reading_cant_use_up_what_a_cancel_needs() {
    let dir = Scratch::new("changes");
    for remaining in [4_000, 500] {
        let script = looks(&[State::Running], 1);
        let changes = script.changes.clone();
        let answer = cancel(&spent(script, remaining, &dir)).await;
        assert!(answer.is_ok(), "{remaining}: {:?}", answer.err());
        assert_eq!(*lock(&changes), ["cancel o/r 7"]);
    }
    let script = looks(&[State::Running], 1);
    let changes = script.changes.clone();
    assert_eq!(cancel(&spent(script, 0, &dir)).await.expect_err("nothing left").code(), "rate_limited");
    assert_eq!(*lock(&changes), [""; 0]);
}

/// A cancel of a run that has ended changes nothing, so no limit on changes counts it. It still looks.
#[tokio::test]
async fn a_cancel_is_no_way_to_look_without_a_limit() {
    let dir = Scratch::new("changes");
    let ctx = spent(looks(&[State::Passed], 1), 4_000, &dir);
    let mut codes = std::collections::BTreeMap::new();
    for _ in 0..100 {
        *codes.entry(cancel(&ctx).await.expect_err("it has ended").code()).or_insert(0) += 1;
    }
    assert_eq!(codes, [("wrong_state", 20), ("too_fast", 80)].into());
}

/// GitHub says with the look that it was the last request.
#[tokio::test]
async fn nothing_is_sent_or_counted_when_the_look_was_the_last_request() {
    let server = FakeServer::start(|_, _| {
        let run = json!({
            "id": 7, "name": "CI", "display_title": "Fix it", "event": "push", "status": "in_progress", "run_attempt": 1,
            "head_branch": "main", "head_sha": "a".repeat(40), "html_url": "https://github.com/o/r/actions/runs/7",
        });
        Reply::json(&run)
            .with("x-ratelimit-limit", "5000")
            .with("x-ratelimit-remaining", "0")
            .with("x-ratelimit-reset", (NOW + 3_000).to_string())
    })
    .await;
    let dir = Scratch::new("changes");
    let mut ctx = spent(Script::default(), 4_000, &dir);
    let host = Host::parse(&server.address).expect("an address");
    let github = GitHub::new(&host, Token("not a token".into()), mek_tls::Trust::WebPki, ctx.clock.clone()).expect("a client");
    ctx.backend = Arc::new(github.counted_in(ctx.budget.clone()));
    assert_eq!(cancel(&ctx).await.expect_err("nothing left").code(), "rate_limited");
    assert_eq!(server.paths(), ["/api/v3/repos/o/r/actions/runs/7"]);
    assert_eq!(std::fs::read_to_string(dir.join("state/mek/agent-changes")).expect("the file"), "");
}

#[cfg(unix)]
#[tokio::test]
async fn nobody_else_can_read_the_count() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = Scratch::new("changes");
    let folder = dir.join("state/mek");
    let file = folder.join("agent-changes");
    std::fs::create_dir_all(&folder).expect("mkdir");
    std::fs::write(&file, "").expect("write");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    assert_eq!(change_at(&counted_in(&dir), NOW, 7).await, Ok(()));
    let mode = |path: &Path| std::fs::metadata(path).expect("metadata").permissions().mode() & 0o7777;
    assert_eq!((mode(&folder), mode(&file)), (0o700, 0o600));
}

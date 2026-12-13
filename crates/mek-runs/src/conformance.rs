//! The [`Store`] contract as a suite that any store runs: here on [`MemStore`](crate::MemStore), in the e2e suite
//! on `PgStore` too. [`replay`] is its model test: meks that crash, restart and overlap at any point.

use crate::{
    Answer, Boot, Call, Commit, Error, Held, Inputs, Job, MAX_ATTEMPTS, MAX_JOBS, NewRun, Opened, Outcome, Run, RunId, Scope, Seen, Store,
};
use mek_core::random::{Pcg32, Random as _};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

fn commit(n: u8) -> Commit {
    Commit::new(&format!("{n:02x}").repeat(20)).expect("40 hex digits")
}

fn about(repository: &str, scope: Scope, files: u8) -> NewRun {
    NewRun { repository: repository.to_owned(), scope, files: commit(files), head: Some(commit(0xee)), round: 1 }
}

fn call(function: &str, machine: bool, inputs: Option<&str>) -> Call {
    let inputs = inputs.map(|version| Inputs::new(function, &Value::Null, version, []));
    Call::new(function, Value::Null, machine, inputs).expect("a call")
}

fn answer(outcome: Outcome) -> Answer {
    Answer::new(outcome, json!({"ok": outcome.is_fine()}), outcome.as_str()).expect("an answer")
}

async fn boot(s: &dyn Store) -> Boot {
    s.boot().await.expect("boot")
}

async fn opened(s: &dyn Store, run: &NewRun) -> Held {
    match s.open(boot(s).await, run).await.expect("open") {
        Opened::New(held) => held,
        Opened::Known(id) => panic!("run {id} is there already: {run:?}"),
    }
}

async fn seen(s: &dyn Store, run: RunId) -> Seen {
    s.look(run).await.expect("look").expect("the run")
}

/// Every check, on one store: each has a repository of its own.
pub async fn run_all(s: Arc<dyn Store>) {
    the_same_files_are_one_run(&*s).await;
    the_same_call_is_one_job(&*s).await;
    values_come_back_as_they_were(&*s).await;
    a_failed_machine_gets_one_more_attempt(&*s).await;
    only_a_run_whose_jobs_all_passed_can_pass(&*s).await;
    answers_go_to_whom_they_may(&*s).await;
    a_run_has_a_limit_of_jobs(&*s).await;
    the_mek_before_cant_write(&*s).await;
    only_a_later_mek_takes_over(&*s).await;
    work_that_begins_again_has_new_inputs(&*s).await;
    many_at_once_agree(&s).await;
}

pub async fn the_same_files_are_one_run(s: &dyn Store) {
    let run = about("conformance/open", Scope::Pull(5), 1);
    let first = opened(s, &run).await;
    assert_eq!(s.open(boot(s).await, &run).await, Ok(Opened::Known(first.run())), "a delivery that came twice");
    let (found, jobs) = seen(s, first.run()).await;
    assert_eq!((found.about, found.outcome, jobs), (run.clone(), None, vec![]));
    s.end(first, Outcome::Failed, "a\0b").await.expect("end");
    assert_eq!(s.open(boot(s).await, &run).await, Ok(Opened::Known(first.run())), "also after it has ended");
    let found = seen(s, first.run()).await.0;
    assert_eq!((found.outcome, found.summary.as_deref()), (Some(Outcome::Failed), Some("a\u{fffd}b")));
    for other in [
        NewRun { round: 2, ..run.clone() },
        NewRun { scope: Scope::Main, head: None, ..run.clone() },
        NewRun { files: commit(2), ..run.clone() },
        NewRun { repository: "conformance/open2".to_owned(), ..run.clone() },
    ] {
        let held = opened(s, &other).await;
        assert_eq!(seen(s, held.run()).await.0.about, other);
        s.end(held, Outcome::Cancelled, "").await.expect("end");
    }
    for bad in [String::new(), "a\0".to_owned(), "a".repeat(201)] {
        assert!(matches!(s.open(boot(s).await, &NewRun { repository: bad, ..run.clone() }).await, Err(Error::Refused(_))));
    }
    assert_eq!(s.look(RunId::MAX).await, Ok(None));
}

pub async fn the_same_call_is_one_job(s: &dyn Store) {
    let held = opened(s, &about("conformance/call", Scope::Main, 1)).await;
    let with = |function: &str, arguments: Value| Call::new(function, arguments, false, None).expect("a call");
    let calls =
        [with("test", json!([])), with("test", json!([{"a": 1, "b": 2}])), with("test", json!([{"a": 1}])), with("lint", json!([]))];
    let mut ids = Vec::new();
    for call in &calls {
        ids.push(s.call(held, call).await.expect("call").id);
    }
    assert!(ids.windows(2).all(|w| w[0] < w[1]), "{ids:?}");
    // Equal JSON, another order.
    let again = with("test", serde_json::from_str(r#"[{"b": 2, "a": 1}]"#).expect("JSON"));
    assert_eq!(s.call(held, &again).await.expect("call").id, ids[1]);
    let job = s.finish(held, ids[0], 1, &answer(Outcome::Failed)).await.expect("finish");
    assert_eq!(job.answer, Some(answer(Outcome::Failed)));
    assert_eq!(s.call(held, &calls[0]).await, Ok(job.clone()), "a call that has an answer gets it");
    assert_eq!(s.finish(held, ids[0], 1, &answer(Outcome::Passed)).await, Ok(job), "the first answer stays");
    assert!(matches!(s.finish(held, ids[3] + 1000, 1, &answer(Outcome::Passed)).await, Err(Error::Refused(_))));
    let order: Vec<_> = seen(s, held.run()).await.1.iter().map(|job| job.id).collect();
    assert_eq!(order, ids);
    s.end(held, Outcome::Failed, "").await.expect("end");
    let jobs = seen(s, held.run()).await.1;
    let outcomes: Vec<_> = jobs.iter().map(|j| j.answer.as_ref().map(|a| a.outcome)).collect();
    assert_eq!(outcomes[..2], [Some(Outcome::Failed), Some(Outcome::Cancelled)], "its open jobs end with it");
    assert_eq!(s.finish(held, ids[1], 1, &answer(Outcome::Passed)).await, Err(Error::Lost));
}

pub async fn values_come_back_as_they_were(s: &dyn Store) {
    let held = opened(s, &about("conformance/values", Scope::Main, 1)).await;
    let odd =
        json!({"": null, "é\u{1}\u{202e}": [1.0, 1, -0.5, 1e300, 5e-324, u64::MAX, i64::MIN, true], "\"\\": {"a": []}, "b": "\r\n$1"});
    let call = Call::new("odd", odd.clone(), false, None).expect("a call");
    let job = s.call(held, &call).await.expect("call");
    assert_eq!(job.arguments, odd);
    let given = Answer::new(Outcome::Passed, odd, "\u{1b}[31m\u{feff}'").expect("an answer");
    assert_eq!(s.finish(held, job.id, 1, &given).await.expect("finish").answer.as_ref(), Some(&given));
    assert_eq!(s.call(held, &call).await.expect("call").answer, Some(given));
    s.end(held, Outcome::Passed, "").await.expect("end");
}

pub async fn a_failed_machine_gets_one_more_attempt(s: &dyn Store) {
    let held = opened(s, &about("conformance/machine", Scope::Main, 1)).await;
    let test = call("test", true, Some("1"));
    let job = s.call(held, &test).await.expect("call");
    let again = s.finish(held, job.id, 1, &answer(Outcome::NoAnswer)).await.expect("finish");
    assert_eq!((again.attempt, &again.answer), (2, &None), "to be tried again");
    assert_eq!(s.finish(held, job.id, 1, &answer(Outcome::NoAnswer)).await, Ok(again.clone()), "told twice, counted once");
    assert_eq!(s.finish(held, job.id, 1, &answer(Outcome::Passed)).await, Ok(again), "the first machine is late");
    let last = s.finish(held, job.id, 2, &answer(Outcome::NoAnswer)).await.expect("finish");
    assert_eq!((last.attempt, last.answer), (2, Some(answer(Outcome::NoAnswer))));
    assert_eq!(s.end(held, Outcome::Passed, "").await, Err(Error::NotPassed), "nobody knows, so it isn't green");
    s.end(held, Outcome::NoAnswer, "").await.expect("end");

    let next = opened(s, &about("conformance/machine", Scope::Main, 2)).await;
    let job = s.call(next, &test).await.expect("call");
    assert_eq!(job.answer, None, "no answer is nothing to reuse");
    s.finish(next, job.id, 1, &answer(Outcome::NoAnswer)).await.expect("finish");
    let job = s.finish(next, job.id, 2, &answer(Outcome::Passed)).await.expect("finish");
    assert_eq!(job.answer, Some(answer(Outcome::Passed)), "the second attempt counts");
    s.end(next, Outcome::Passed, "").await.expect("end");
}

pub async fn only_a_run_whose_jobs_all_passed_can_pass(s: &dyn Store) {
    let mut files = 0;
    for (outcomes, green) in [
        (&[][..], false),
        (&[Some(Outcome::Passed)], true),
        (&[Some(Outcome::Skipped)], true),
        (&[Some(Outcome::Passed), Some(Outcome::Skipped)], true),
        (&[Some(Outcome::Passed), None], false),
        (&[Some(Outcome::Failed), Some(Outcome::Passed)], false),
        (&[Some(Outcome::Passed), Some(Outcome::Cancelled)], false),
    ] {
        files += 1;
        let held = opened(s, &about("conformance/green", Scope::Main, files)).await;
        for (n, outcome) in outcomes.iter().enumerate() {
            let job = s.call(held, &call(&format!("f{n}"), false, None)).await.expect("call");
            if let Some(outcome) = outcome {
                s.finish(held, job.id, 1, &answer(*outcome)).await.expect("finish");
            }
        }
        assert!(matches!(s.end(held, Outcome::Skipped, "").await, Err(Error::Refused(_))));
        assert_eq!(s.end(held, Outcome::Passed, "").await, if green { Ok(()) } else { Err(Error::NotPassed) }, "{outcomes:?}");
        if !green {
            assert_eq!(seen(s, held.run()).await.0.outcome, None, "it stays open");
            s.end(held, Outcome::Failed, "").await.expect("end");
        }
    }
}

pub async fn answers_go_to_whom_they_may(s: &dyn Store) {
    const MINE: &str = "conformance/share";
    let (main, five, six) = (Scope::Main, Scope::Pull(5), Scope::Pull(6));
    let mut files = 0;
    let mut version = 0;
    for (machine, from, to, repository, shared) in [
        (true, main, five, MINE, true),
        (true, main, main, MINE, true),
        (true, five, five, MINE, true),
        (true, five, six, MINE, false),
        (true, five, main, MINE, false),
        (false, five, six, MINE, true),
        (false, five, main, MINE, true),
        (false, main, main, "conformance/other", false),
    ] {
        let case = format!("machine {machine}: {from} to {to} of {repository}");
        version += 1;
        let test = call("test", machine, Some(&version.to_string()));
        files += 2;
        let source = opened(s, &about(MINE, from, files)).await;
        let made = s.call(source, &test).await.expect("call");
        s.finish(source, made.id, 1, &answer(Outcome::Passed)).await.expect("finish");

        let user = opened(s, &about(repository, to, files + 1)).await;
        let got = s.call(user, &test).await.expect("call");
        assert_eq!((got.answer.is_some(), got.answer_from), (shared, shared.then_some(made.id)), "{case}");
        let other = call("lint", machine, Some(&version.to_string()));
        assert_eq!(s.call(user, &other).await.expect("call").answer_from, None, "{case}: another function has other inputs");
        s.end(source, Outcome::Passed, "").await.expect("end");
        s.end(user, Outcome::Failed, "").await.expect("end");
    }
    // Only what passed, and only with inputs.
    for (outcome, inputs) in [(Outcome::Failed, Some("f")), (Outcome::Skipped, Some("s")), (Outcome::Passed, None)] {
        files += 2;
        let (source, user) = (opened(s, &about(MINE, main, files)).await, opened(s, &about(MINE, main, files + 1)).await);
        let test = call("test", false, inputs);
        let made = s.call(source, &test).await.expect("call");
        s.finish(source, made.id, 1, &answer(outcome)).await.expect("finish");
        assert_eq!(s.call(user, &test).await.expect("call").answer, None, "{outcome:?} {inputs:?}");
        for held in [source, user] {
            s.end(held, Outcome::Cancelled, "").await.expect("end");
        }
    }
}

pub async fn a_run_has_a_limit_of_jobs(s: &dyn Store) {
    let held = opened(s, &about("conformance/limit", Scope::Main, 1)).await;
    for n in 0..MAX_JOBS {
        s.call(held, &call(&format!("f{n}"), false, None)).await.expect("call");
    }
    assert_eq!(s.call(held, &call("more", false, None)).await, Err(Error::TooManyJobs));
    assert!(s.call(held, &call("f0", false, None)).await.is_ok(), "a call it has is no new job");
    assert_eq!(seen(s, held.run()).await.1.len(), MAX_JOBS);
    s.end(held, Outcome::Failed, "").await.expect("end");
}

pub async fn the_mek_before_cant_write(s: &dyn Store) {
    let run = about("conformance/restart", Scope::Main, 1);
    let old = opened(s, &run).await;
    let test = call("test", false, None);
    let job = s.call(old, &test).await.expect("call");
    let later = boot(s).await;
    let open = s.take_over(later).await.expect("take over");
    let (new, found) = open.into_iter().find(|(held, _)| held.run() == old.run()).expect("the open run");
    assert_eq!((found.about, found.outcome), (run, None));
    let before = seen(s, old.run()).await;
    assert_eq!(s.call(old, &call("lint", false, None)).await, Err(Error::Lost));
    assert_eq!(s.finish(old, job.id, 1, &answer(Outcome::Failed)).await, Err(Error::Lost));
    assert_eq!(s.end(old, Outcome::Cancelled, "").await, Err(Error::Lost));
    assert_eq!(seen(s, old.run()).await, before, "a mek that stops cancels nothing");
    assert_eq!(s.call(new, &test).await, Ok(job.clone()), "the program finds its job");
    s.finish(new, job.id, 1, &answer(Outcome::Passed)).await.expect("finish");
    s.end(new, Outcome::Passed, "").await.expect("end");
    let open = s.take_over(boot(s).await).await.expect("take over");
    assert!(open.iter().all(|(held, _)| held.run() != new.run()), "it has ended");
    assert_eq!(s.end(new, Outcome::Failed, "").await, Err(Error::Lost));
}

/// A deploy, in which both meks run for a while: what the old one opens goes to the new one at its next look, and
/// nothing goes back.
pub async fn only_a_later_mek_takes_over(s: &dyn Store) {
    let (old, new) = (boot(s).await, boot(s).await);
    assert!(new > old);
    let run = |files| about("conformance/deploy", Scope::Main, files);
    let open = async |boot, files| match s.open(boot, &run(files)).await.expect("open") {
        Opened::New(held) => held,
        Opened::Known(id) => panic!("run {id} is there already"),
    };
    let taken = async |boot| {
        let open = s.take_over(boot).await.expect("take over");
        open.into_iter().filter(|(_, run)| run.about.repository == "conformance/deploy").map(|(held, _)| held).collect::<Vec<_>>()
    };
    let (first, mine) = (open(old, 1).await, open(new, 2).await);
    let found = taken(new).await;
    assert_eq!(found.iter().map(|h| h.run()).collect::<Vec<_>>(), [first.run()], "not its own");
    assert_eq!(taken(new).await, [], "each once");
    let late = open(old, 3).await;
    assert_eq!(taken(old).await, [], "neither its own nor a later mek's");
    assert_eq!(s.end(first, Outcome::Cancelled, "").await, Err(Error::Lost));
    let late_found = taken(new).await;
    assert_eq!(late_found.iter().map(|h| h.run()).collect::<Vec<_>>(), [late.run()]);
    for held in [mine, found[0], late_found[0]] {
        s.end(held, Outcome::Cancelled, "").await.expect("still its own");
    }
}

/// A deploy between the two calls: the second mek does the work, so the answer is for its inputs.
pub async fn work_that_begins_again_has_new_inputs(s: &dyn Store) {
    let inputs = |call: &Call| call.inputs;
    let held = opened(s, &about("conformance/versions", Scope::Main, 1)).await;
    for machine in [false, true] {
        let name = if machine { "test" } else { "lint" };
        let (one, two) = (call(name, machine, Some("1")), call(name, machine, Some("2")));
        let first = s.call(held, &one).await.expect("call");
        let then = s.call(held, &two).await.expect("call");
        assert_eq!((then.id, then.inputs), (first.id, inputs(if machine { &one } else { &two })), "machine: {machine}");
        s.finish(held, first.id, 1, &answer(Outcome::Passed)).await.expect("finish");
        assert_eq!(s.call(held, &call(name, machine, Some("3"))).await.expect("call").inputs, then.inputs, "an answer keeps its inputs");
    }
    s.end(held, Outcome::Passed, "").await.expect("end");
}

pub async fn many_at_once_agree(s: &Arc<dyn Store>) {
    async fn all<T: Send + 'static, F: Future<Output = T> + Send + 'static>(
        work: impl Fn(Arc<dyn Store>) -> F,
        s: &Arc<dyn Store>,
    ) -> Vec<T> {
        let tasks: tokio::task::JoinSet<T> = (0..8).map(|_| work(s.clone())).collect();
        tasks.join_all().await
    }
    let run = about("conformance/many", Scope::Main, 1);
    let opened = all(
        move |s| {
            let run = run.clone();
            async move { s.open(s.boot().await.expect("boot"), &run).await.expect("open") }
        },
        s,
    )
    .await;
    let new: Vec<Held> = opened.iter().filter_map(|o| if let Opened::New(held) = o { Some(*held) } else { None }).collect();
    assert_eq!(new.len(), 1, "{opened:?}");
    let held = new[0];
    let jobs = all(move |s| async move { s.call(held, &call("test", true, Some("many"))).await.expect("call").id }, s).await;
    assert!(jobs.iter().all(|id| *id == jobs[0]), "{jobs:?}");
    let take = |s: Arc<dyn Store>| async move { s.take_over(s.boot().await.expect("boot")).await.expect("take over") };
    let taken = all(take, s).await;
    let rights: Vec<Held> = taken.into_iter().flatten().map(|(h, _)| h).filter(|h| h.run() == held.run()).collect();
    assert_ne!(rights, [], "somebody has it");
    let mut last = 0;
    for right in rights {
        match s.call(right, &call("lint", false, None)).await {
            Ok(_) => last += 1,
            Err(e) => assert_eq!(e, Error::Lost),
        }
    }
    assert_eq!(last, 1, "one of them has the run");
    for (held, _) in s.take_over(boot(&**s).await).await.expect("take over") {
        s.end(held, Outcome::Cancelled, "").await.expect("end");
    }
}

/// How often a [`replay`] got to what it is for.
#[derive(Clone, Copy, Debug, Default)]
pub struct Reached {
    /// Writes of a mek that no longer had the run.
    pub lost: usize,
    pub reused: usize,
    pub second_attempts: usize,
    pub passed: usize,
    /// Open runs that a mek found when it started.
    pub found: usize,
}

/// `len` steps for [`replay`].
pub fn steps(seed: u64, len: usize) -> Vec<u32> {
    let mut random = Pcg32::seeded(seed);
    std::iter::repeat_with(|| random.next_u32()).take(len).collect()
}

/// Picks one of `of` with the bits of `step` from `bit` on.
fn pick(step: u32, bit: u32, of: usize) -> usize {
    usize::try_from(step >> bit).expect("32 bits") % of
}

type All = BTreeMap<RunId, Seen>;

/// How a job ends in a [`replay`]: mostly well, or no run would ever be green.
const JOBS_END: &[Outcome] =
    &[Outcome::Passed, Outcome::Passed, Outcome::Passed, Outcome::Passed, Outcome::NoAnswer, Outcome::NoAnswer, Outcome::Failed];

/// Two meks on one store, each step one thing that one of them does: open a run, call, finish a job, end a run, look
/// for runs to take over, or crash and start again. A reply can be lost, as when mek stops between the write and the answer. After
/// each step it looks at every run and says what is wrong, if anything is.
///
/// `repository` has to be new to the store, and no one else may take runs over meanwhile.
pub async fn replay(s: &dyn Store, repository: &str, steps: &[u32]) -> Result<Reached, String> {
    let scopes = [Scope::Main, Scope::Pull(5), Scope::Pull(6)];
    let mut meks: [BTreeMap<RunId, Held>; 2] = Default::default();
    let mut holders: BTreeMap<RunId, Held> = BTreeMap::new();
    let mut boots = [boot(s).await, boot(s).await];
    let (mut before, mut reached) = (All::new(), Reached::default());
    for (n, &step) in steps.iter().enumerate() {
        let fail = |what: String| Err(format!("step {n}, {step:#010x}: {what}"));
        let lost_reply = step.is_multiple_of(8);
        let mek = pick(step, 3, 2);
        let held = meks[mek].values().nth(pick(step, 4, meks[mek].len().max(1))).copied();
        let current = held.is_some_and(|h| holders.get(&h.run()) == Some(&h) && before[&h.run()].0.outcome.is_none());
        let act = pick(step, 8, 16);
        let what = match (act, held) {
            (0, _) => {
                if pick(step, 12, 2) == 0 {
                    meks[mek].clear();
                    boots[mek] = s.boot().await.map_err(|e| e.to_string())?;
                }
                let found = match look(s, boots[mek], repository, &before, &holders).await {
                    Ok(found) => found,
                    Err(e) => return fail(e),
                };
                reached.found += found.len();
                holders.extend(found.iter().map(|(held, _)| (held.run(), *held)));
                if !lost_reply {
                    meks[mek].extend(found.iter().map(|(held, _)| (held.run(), *held)));
                }
                Ok(())
            }
            (1..=2, _) | (_, None) => {
                let which = pick(step, 12, 12);
                let run = about(repository, scopes[which % 3], u8::try_from(which).expect("below 12"));
                let known = before.values().find(|(r, _)| r.about == run).map(|(r, _)| r.id);
                match (s.open(boots[mek], &run).await.map_err(|e| e.to_string())?, known) {
                    (Opened::New(held), None) => {
                        holders.insert(held.run(), held);
                        before.insert(held.run(), (Run { id: held.run(), about: run, outcome: None, summary: None }, Vec::new()));
                        if !lost_reply {
                            meks[mek].insert(held.run(), held);
                        }
                    }
                    (Opened::Known(id), Some(known)) if id == known => {}
                    (opened, known) => return fail(format!("{opened:?}, but the run was {known:?}")),
                }
                Ok(())
            }
            (3..=7, Some(held)) => {
                let (function, machine) = [("plan", false), ("test", true), ("lint", true)][pick(step, 12, 3)];
                let version = ["1", "2"][pick(step, 16, 2)];
                let call = call(function, machine, (pick(step, 18, 8) > 0).then_some(version));
                s.call(held, &call).await.map(|job| reached.reused += usize::from(job.answer_from.is_some()))
            }
            (8..=14, Some(held)) => {
                let jobs = &before[&held.run()].1;
                let Some(job) = jobs.get(pick(step, 12, jobs.len().max(1))) else { continue };
                // Sometimes the machine of the attempt before.
                let attempt = if pick(step, 16, 4) == 0 { 1 } else { job.attempt };
                let outcome = JOBS_END[pick(step, 18, JOBS_END.len())];
                s.finish(held, job.id, attempt, &answer(outcome)).await.map(|after| {
                    reached.second_attempts += usize::from(after.attempt > job.attempt);
                })
            }
            (_, Some(held)) => {
                let outcome = [Outcome::Passed, Outcome::Passed, Outcome::Passed, Outcome::Failed, Outcome::Cancelled][pick(step, 12, 5)];
                match s.end(held, outcome, "the end").await {
                    Err(Error::NotPassed) if outcome == Outcome::Passed => Ok(()),
                    ended => ended.map(|()| reached.passed += usize::from(outcome == Outcome::Passed)),
                }
            }
        };
        let mut now = All::new();
        for id in before.keys() {
            now.insert(*id, s.look(*id).await.map_err(|e| e.to_string())?.ok_or(format!("step {n}: run {id} is gone"))?);
        }
        match what {
            Err(Error::Lost) if !current => {
                reached.lost += 1;
                if now != before {
                    return fail("a mek that lost the run wrote to it".to_owned());
                }
            }
            Err(e) => return fail(format!("{e}, and it had the run: {current}")),
            Ok(()) if act > 2 && held.is_some() && !current => {
                return fail("a mek that lost the run could write to it".to_owned());
            }
            Ok(()) => {}
        }
        if let Some(what) = now.values().find_map(|(run, jobs)| wrong(run, jobs, &before[&run.id], &now)) {
            return fail(what);
        }
        before = now;
    }
    finish_all(s, repository).await?;
    Ok(reached)
}

/// Takes over what `boot` may, and checks that it is every open run of an earlier one.
async fn look(
    s: &dyn Store,
    boot: Boot,
    repository: &str,
    runs: &All,
    holders: &BTreeMap<RunId, Held>,
) -> Result<Vec<(Held, Run)>, String> {
    let mut found = s.take_over(boot).await.map_err(|e| e.to_string())?;
    found.retain(|(_, run)| run.about.repository == repository);
    let open = runs.values().filter(|(run, _)| run.outcome.is_none()).map(|(run, _)| run.id);
    let earlier: Vec<RunId> = open.filter(|id| holders[id].epoch < boot.0).collect();
    if found.iter().map(|(held, _)| held.run()).collect::<Vec<_>>() != earlier {
        return Err(format!("the open runs of earlier meks are {earlier:?}, found {found:?}"));
    }
    Ok(found)
}

/// What no run may ever show, given how it was one step before and all others.
fn wrong(run: &Run, jobs: &[Job], (run_before, jobs_before): &Seen, all: &All) -> Option<String> {
    let outcome = |job: &Job| job.answer.as_ref().map(|a| a.outcome);
    if run_before.outcome.is_some() && (run, jobs) != (run_before, jobs_before.as_slice()) {
        return Some(format!("run {} changed after its end", run.id));
    }
    if run.outcome == Some(Outcome::Passed) && (jobs.is_empty() || !jobs.iter().all(|j| outcome(j).is_some_and(Outcome::is_fine))) {
        return Some(format!("run {} is green with {jobs:?}", run.id));
    }
    for (n, job) in jobs.iter().enumerate() {
        let wrong = |what: &str| Some(format!("{what}: {job:?}, before {:?}", jobs_before.get(n)));
        if jobs[..n].iter().any(|other| other.function == job.function) {
            return wrong("one call, two jobs");
        }
        if run.outcome.is_some() && job.answer.is_none() {
            return wrong("the run has ended and its job hasn't");
        }
        if !(1..=MAX_ATTEMPTS).contains(&job.attempt) || (outcome(job) == Some(Outcome::NoAnswer) && job.attempt < MAX_ATTEMPTS) {
            return wrong("a wrong number of attempts");
        }
        if let Some(old) = jobs_before.get(n)
            && (old.id != job.id || old.attempt > job.attempt || (old.answer.is_some() && old != job))
        {
            return wrong("a job lost what it had");
        }
        if let Some(from) = job.answer_from {
            let source = all.values().find_map(|(r, jobs)| jobs.iter().find(|j| j.id == from).map(|j| (r, j)));
            let may = source.is_some_and(|(r, j)| {
                let shared = !j.machine || r.about.scope == Scope::Main || r.about.scope == run.about.scope;
                shared && j.answer == job.answer && j.inputs == job.inputs && j.inputs.is_some() && j.answer_from.is_none()
            });
            if !may || outcome(job) != Some(Outcome::Passed) {
                return wrong("an answer it may not have");
            }
        }
    }
    (jobs.len() < jobs_before.len()).then(|| format!("run {} lost a job", run.id))
}

/// Whatever happened, a mek that starts can bring every open run to a green end.
async fn finish_all(s: &dyn Store, repository: &str) -> Result<(), String> {
    for (held, run) in s.take_over(boot(s).await).await.map_err(|e| e.to_string())? {
        if run.about.repository != repository {
            continue;
        }
        let (_, jobs) = s.look(held.run()).await.map_err(|e| e.to_string())?.ok_or("no run")?;
        let mut green = true;
        for job in &jobs {
            let job = s.finish(held, job.id, job.attempt, &answer(Outcome::Passed)).await.map_err(|e| e.to_string())?;
            green &= job.answer.is_some_and(|a| a.outcome.is_fine());
        }
        let outcome = if green && !jobs.is_empty() { Outcome::Passed } else { Outcome::Failed };
        s.end(held, outcome, "").await.map_err(|e| format!("{e}: run {} with {jobs:?}", held.run()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemStore;

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn mem_store_meets_the_contract() {
        run_all(Arc::new(MemStore::default())).await;
    }

    mod model {
        use super::*;
        use tear_pbt::prelude::*;
        use tear_pbt::property;

        #[test]
        fn no_crash_loses_doubles_or_misplaces_an_answer() {
            let runtime = tokio::runtime::Builder::new_current_thread().build().expect("a runtime");
            property(gens::vec(gens::u32_range(0..=u32::MAX), 20..=160), move |cx, steps: Vec<u32>| {
                let reached = runtime.block_on(replay(&MemStore::default(), "model/model", &steps));
                prop_assert!(reached.is_ok(), "{reached:?}");
                let reached = reached.unwrap_or_default();
                for (what, times) in [
                    ("a write after the run was lost", reached.lost),
                    ("an answer reused", reached.reused),
                    ("a second attempt", reached.second_attempts),
                    ("a green run", reached.passed),
                    ("an open run found at start", reached.found),
                ] {
                    if times > 0 {
                        cx.collect(what);
                    }
                }
            })
            .cover("a write after the run was lost", 10.0)
            .cover("an answer reused", 5.0)
            .cover("a second attempt", 10.0)
            .cover("a green run", 5.0)
            .cover("an open run found at start", 10.0)
            .check();
        }
    }
}

//! The [`Store`] contract as a suite that any store runs: here on [`MemStore`](crate::MemStore), in the e2e suite
//! on `PgStore` too. [`replay`] is its model test: meks that crash, restart and overlap at any point.

use crate::{
    Answer, Boot, Call, Commit, Ending, Error, Facts, Held, Inputs, Job, JobId, MAX_ATTEMPTS, MAX_JOBS, NewRun, Opened, Outcome,
    Repository, Run, RunId, Scope, Seen, Store,
};
use mek_core::random::{Pcg32, Random as _};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use tokio::task::JoinSet;

fn commit(n: u8) -> Commit {
    Commit::new(&format!("{n:02x}").repeat(20)).expect("40 hex digits")
}

/// Each name has a number of its own.
fn repository(name: &str) -> Repository {
    let digest = crate::digest([name]);
    let id = digest.iter().take(7).fold(0, |id, b| id << 8 | u64::from(*b));
    Repository { id, name: name.to_owned() }
}

fn about(name: &str, scope: Scope, files: u8) -> NewRun {
    NewRun { repository: repository(name), scope, files: commit(files), head: Some(commit(0xee)), round: 1 }
}

/// What a test's job can see besides its files: nothing.
pub const NO_FACTS: Facts<'static> =
    Facts { mek: "", rust: None, machine: None, commit: None, main: None, pull: None, labels: None, attributes: None, outside: &[] };

fn call(function: &str, machine: bool, inputs: Option<&str>) -> Call {
    let inputs = inputs.map(|version| Inputs::new(function, &Value::Null, &Facts { mek: version, ..NO_FACTS }, []));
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
        known => panic!("{known:?}: {run:?}"),
    }
}

async fn seen(s: &dyn Store, run: RunId) -> Seen {
    s.look(run).await.expect("look").expect("the run")
}

/// Every check, on one store: each has a repository of its own.
pub async fn run_all(s: Arc<dyn Store>) {
    tokio::join!(
        the_same_files_are_one_run(&*s),
        the_same_call_is_one_job(&*s),
        values_come_back_as_they_were(&*s),
        a_failed_machine_gets_one_more_attempt(&*s),
        the_jobs_decide_how_a_run_ends(&*s),
        an_answer_can_be_taken_back(&*s),
        every_answer_for_the_inputs_is_taken_back(&*s),
        a_good_answer_survives_a_take_back(&*s),
        a_repository_is_its_number(&*s),
        answers_go_to_whom_they_may(&*s),
        a_run_has_a_limit_of_jobs(&*s),
        work_that_begins_again_has_new_inputs(&*s),
        no_copy_escapes_a_take_back(&s),
    );
    // These take runs over, which takes those of any other check too.
    asking_again_changes_nothing(&*s).await;
    an_end_that_nobody_told_is_found_again(&*s).await;
    jobs_that_are_no_longer_called_for_dont_count(&*s).await;
    the_mek_before_cant_write(&*s).await;
    only_a_later_mek_takes_over(&*s).await;
    many_at_once_agree(&s).await;
}

pub async fn the_same_files_are_one_run(s: &dyn Store) {
    let run = about("conformance/open", Scope::Pull(5), 1);
    let first = opened(s, &run).await;
    assert_eq!(s.open(boot(s).await, &run).await, Ok(Opened::Known(first.run())), "a delivery that came twice");
    let (found, jobs) = seen(s, first.run()).await;
    assert_eq!((found.about, found.outcome, jobs), (run.clone(), None, vec![]));
    let ended = s.end(first, Ending::Broken, "a\0b").await.expect("end");
    assert_eq!(s.open(boot(s).await, &run).await, Ok(Opened::Known(first.run())), "also after it has ended");
    let found = seen(s, first.run()).await.0;
    assert_eq!((found.outcome, found.summary.as_deref()), (Some(Outcome::Failed), Some("a\u{fffd}b")));
    assert_eq!(found, ended);
    for other in [
        NewRun { round: 2, ..run.clone() },
        NewRun { scope: Scope::Main, head: None, ..run.clone() },
        NewRun { files: commit(2), ..run.clone() },
        NewRun { repository: repository("conformance/open2"), ..run.clone() },
    ] {
        let held = opened(s, &other).await;
        assert_eq!(seen(s, held.run()).await.0.about, other);
        s.end(held, Ending::Cancelled, "").await.expect("end");
    }
    let id = run.repository.id;
    for (id, name) in [(id, String::new()), (id, "a\0".to_owned()), (id, "a".repeat(201)), (u64::MAX, "a".to_owned())] {
        let bad = NewRun { repository: Repository { id, name }, ..run.clone() };
        assert!(matches!(s.open(boot(s).await, &bad).await, Err(Error::Refused(_))));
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
    s.end(held, Ending::Broken, "").await.expect("end");
    let jobs = seen(s, held.run()).await.1;
    let outcomes: Vec<_> = jobs.iter().map(|j| j.answer.as_ref().map(|a| a.outcome)).collect();
    assert_eq!(outcomes[..2], [Some(Outcome::Failed), Some(Outcome::Cancelled)], "its open jobs end with it");
    assert_eq!(s.finish(held, ids[1], 1, &answer(Outcome::Passed)).await, Err(Error::Ended));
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
    s.end(held, Ending::Done, "").await.expect("end");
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
    let ended = s.end(held, Ending::Done, "").await.expect("end");
    assert_eq!(ended.outcome, Some(Outcome::NoAnswer), "nobody knows, so it is neither green nor red");

    let next = opened(s, &about("conformance/machine", Scope::Main, 2)).await;
    let job = s.call(next, &test).await.expect("call");
    assert_eq!(job.answer, None, "no answer is nothing to reuse");
    s.finish(next, job.id, 1, &answer(Outcome::NoAnswer)).await.expect("finish");
    let job = s.finish(next, job.id, 2, &answer(Outcome::Passed)).await.expect("finish");
    assert_eq!(job.answer, Some(answer(Outcome::Passed)), "the second attempt counts");
    s.end(next, Ending::Done, "").await.expect("end");
}

/// The store gives the verdict: nobody can end a run as passed that didn't, or call the machine's failure the code's.
pub async fn the_jobs_decide_how_a_run_ends(s: &dyn Store) {
    use Outcome::{Cancelled, Failed, NoAnswer, Passed, Skipped};
    let mut files = 0;
    for (outcomes, done, gave_up, broken) in [
        (&[][..], Failed, NoAnswer, Failed),
        (&[Some(Passed)], Passed, NoAnswer, Failed),
        (&[Some(Skipped)], Passed, NoAnswer, Failed),
        (&[Some(Passed), Some(Skipped)], Passed, NoAnswer, Failed),
        (&[Some(Passed), None], Failed, NoAnswer, Failed),
        (&[Some(Passed), Some(Cancelled)], Failed, NoAnswer, Failed),
        (&[Some(Failed), Some(Passed)], Failed, Failed, Failed),
        (&[Some(NoAnswer)], NoAnswer, NoAnswer, NoAnswer),
        (&[Some(Passed), Some(NoAnswer)], NoAnswer, NoAnswer, NoAnswer),
        (&[Some(Failed), Some(NoAnswer)], Failed, Failed, Failed),
        (&[None, Some(NoAnswer)], NoAnswer, NoAnswer, NoAnswer),
    ] {
        for (ending, expected) in
            [(Ending::Done, done), (Ending::GaveUp, gave_up), (Ending::Broken, broken), (Ending::Cancelled, Cancelled)]
        {
            files += 1;
            let held = opened(s, &about("conformance/verdict", Scope::Main, files)).await;
            for (n, outcome) in outcomes.iter().enumerate() {
                let mut job = s.call(held, &call(&format!("f{n}"), false, None)).await.expect("call");
                while let (Some(outcome), None) = (outcome, &job.answer) {
                    job = s.finish(held, job.id, job.attempt, &answer(*outcome)).await.expect("finish");
                }
            }
            let ended = s.end(held, ending, "").await.expect("end");
            assert_eq!(ended.outcome, Some(expected), "{ending:?} with {outcomes:?}");
        }
    }
}

/// A mek that doesn't get the reply asks again, and learns what is true.
pub async fn asking_again_changes_nothing(s: &dyn Store) {
    let run = about("conformance/again", Scope::Main, 1);
    let mine = boot(s).await;
    let Ok(Opened::New(held)) = s.open(mine, &run).await else { panic!("a new run") };
    assert_eq!(s.open(mine, &run).await, Ok(Opened::Mine(held)), "somebody has to run it");
    let test = call("test", false, None);
    let job = s.call(held, &test).await.expect("call");
    assert_eq!(s.call(held, &test).await, Ok(job.clone()));
    let done = s.finish(held, job.id, 1, &answer(Outcome::Passed)).await.expect("finish");
    assert_eq!(s.finish(held, job.id, 1, &answer(Outcome::Passed)).await, Ok(done));
    let ended = s.end(held, Ending::Done, "the first").await.expect("end");
    assert_eq!(ended.outcome, Some(Outcome::Passed));
    assert_eq!(s.end(held, Ending::Broken, "the second").await, Ok(ended.clone()), "it stays as it was");
    assert_eq!(s.call(held, &test).await, Err(Error::Ended));
    assert_eq!(s.open(mine, &run).await, Ok(Opened::Mine(held)), "somebody has to tell GitHub");
    assert_eq!(s.told(held).await, Ok(()));
    assert_eq!(s.told(held).await, Ok(()));
    assert_eq!(s.open(mine, &run).await, Ok(Opened::Known(held.run())), "nothing to do any more");
    assert_eq!(s.end(held, Ending::Broken, "the third").await, Ok(Run { told: true, ..ended }));

    let other = opened(s, &about("conformance/again", Scope::Main, 2)).await;
    let later = boot(s).await;
    let found = s.take_over(later).await.expect("take over");
    assert!(found.runs.iter().any(|(held, _)| held.run() == other.run()));
    assert_eq!(s.take_over(later).await, Ok(found.clone()));
    for (held, _) in found.runs.iter().filter(|(_, run)| run.about.repository == repository("conformance/again")) {
        s.end(*held, Ending::Cancelled, "").await.expect("end");
    }
}

/// A mek that dies between the end of a run and its message to GitHub leaves that to the next one, or the check would
/// stay pending for good.
pub async fn an_end_that_nobody_told_is_found_again(s: &dyn Store) {
    let about = about("conformance/told", Scope::Main, 1);
    let find = async || {
        let found = s.take_over(boot(s).await).await.expect("take over").runs;
        found.into_iter().find(|(_, run)| run.about == about)
    };
    let old = opened(s, &about).await;
    assert!(matches!(s.told(old).await, Err(Error::Refused(_))), "it is still open");
    let ended = s.end(old, Ending::Broken, "why").await.expect("end");
    let (new, run) = find().await.expect("the run that nobody told");
    assert_eq!(run, ended);
    assert_eq!(s.told(old).await, Err(Error::Lost), "another mek does it now");
    assert_eq!(find().await.map(|(_, run)| run), Some(ended.clone()), "and that one can die too");
    assert_eq!(s.told(new).await, Err(Error::Lost));
    let (last, _) = find().await.expect("still untold");
    assert_eq!(s.told(last).await, Ok(()));
    assert_eq!(find().await, None);
    assert_eq!(seen(s, last.run()).await.0, Run { told: true, ..ended });
}

/// A deploy can change how a call looks. Then the program gets new jobs, and those of before don't count: nobody
/// would ever finish them.
pub async fn jobs_that_are_no_longer_called_for_dont_count(s: &dyn Store) {
    let old = opened(s, &about("conformance/changed", Scope::Main, 1)).await;
    for n in 0..MAX_JOBS {
        let job = s.call(old, &call(&format!("old{n}"), n % 2 == 0, None)).await.expect("call");
        if n % 3 == 0 {
            s.finish(old, job.id, 1, &answer(Outcome::Failed)).await.expect("finish");
        }
    }
    let found = s.take_over(boot(s).await).await.expect("take over").runs;
    let (held, _) = found.into_iter().find(|(held, _)| held.run() == old.run()).expect("the open run");
    for n in 0..MAX_JOBS {
        let job = s.call(held, &call(&format!("new{n}"), false, None)).await.expect("the old ones take no room");
        s.finish(held, job.id, 1, &answer(Outcome::Passed)).await.expect("finish");
    }
    assert_eq!(s.call(held, &call("old0", true, None)).await, Err(Error::TooManyJobs));
    assert_eq!(s.end(held, Ending::Done, "").await.expect("end").outcome, Some(Outcome::Passed));
    let jobs = seen(s, held.run()).await.1;
    assert!(jobs.len() == 2 * MAX_JOBS && jobs.iter().all(|job| job.answer.is_some()), "{jobs:?}");
}

/// A wrong answer goes with everything that came from it, whichever job of them is named.
pub async fn an_answer_can_be_taken_back(s: &dyn Store) {
    for (round, name_a_copy) in [(0, false), (10, true)] {
        let version = format!("back{round}");
        let test = call("test", false, Some(&version));
        let run = |files: u8| about("conformance/back", Scope::Pull(files.into()), round + files);
        let first = opened(s, &run(1)).await;
        let made = s.call(first, &test).await.expect("call");
        assert!(matches!(s.take_back(made.id).await, Err(Error::Refused(_))), "there is no answer yet");
        s.finish(first, made.id, 1, &answer(Outcome::Passed)).await.expect("finish");
        s.end(first, Ending::Done, "").await.expect("end");
        let (ended, open) = (opened(s, &run(2)).await, opened(s, &run(3)).await);
        let copy = s.call(ended, &test).await.expect("call");
        assert_eq!(copy.answer_from, Some(made.id));
        s.end(ended, Ending::Done, "").await.expect("end");
        s.call(open, &test).await.expect("call");

        let all = vec![first.run(), ended.run(), open.run()];
        let named = if name_a_copy { copy.id } else { made.id };
        assert_eq!(s.take_back(named).await, Ok(all.clone()));
        assert_eq!(s.take_back(named).await, Ok(all.clone()), "asked again");
        for run in &all {
            assert!(seen(s, *run).await.1.iter().all(|job| job.taken_back), "{run}");
        }
        assert_eq!(seen(s, ended.run()).await.0.outcome, Some(Outcome::Passed), "what was said was said");
        let open = s.end(open, Ending::Done, "").await.expect("end");
        assert_eq!(open.outcome, Some(Outcome::NoAnswer), "no run passes with it");

        let next = opened(s, &run(4)).await;
        let job = s.call(next, &test).await.expect("call");
        assert_eq!(job.answer, None, "neither the first nor a copy is used again");
        s.finish(next, job.id, 1, &answer(Outcome::Passed)).await.expect("finish");
        s.end(next, Ending::Done, "").await.expect("end");
        let last = opened(s, &run(5)).await;
        assert_eq!(s.call(last, &test).await.expect("call").answer_from, Some(job.id), "the new answer is");
        s.end(last, Ending::Done, "").await.expect("end");
    }
    assert!(matches!(s.take_back(JobId::MAX).await, Err(Error::Refused(_))));
}

/// Two runs can make an answer for the same inputs at the same time. If one is wrong, so is the other.
pub async fn every_answer_for_the_inputs_is_taken_back(s: &dyn Store) {
    let (main, pull) = (Scope::Main, Scope::Pull);
    // Whose answers there are, which is named, and which are then taken back.
    for (round, machine, scopes, named, gone) in [
        (0, false, [main, pull(5), pull(6)], 0, [true, true, true]),
        (1, false, [pull(5), pull(5), pull(6)], 2, [true, true, true]),
        (2, true, [main, main, pull(6)], 1, [true, true, true]),
        (3, true, [pull(5), pull(5), pull(6)], 0, [true, true, false]),
        (4, true, [main, pull(5), pull(5)], 2, [false, true, true]),
    ] {
        let test = call("test", machine, Some(&format!("same{round}")));
        let mut held = Vec::new();
        for (n, scope) in (0..).zip(scopes) {
            let run = opened(s, &about("conformance/same", scope, 10 * round + n)).await;
            held.push((run, s.call(run, &test).await.expect("call").id));
        }
        for (run, job) in &held {
            s.finish(*run, *job, 1, &answer(Outcome::Passed)).await.expect("finish");
        }
        let elsewhere = opened(s, &about("conformance/elsewhere", main, round)).await;
        let other = s.call(elsewhere, &test).await.expect("call").id;
        s.finish(elsewhere, other, 1, &answer(Outcome::Passed)).await.expect("finish");

        let runs: Vec<RunId> = held.iter().zip(gone).filter(|(_, gone)| *gone).map(|((run, _), _)| run.run()).collect();
        assert_eq!(s.take_back(held[named].1).await, Ok(runs), "round {round}");
        for ((run, _), gone) in held.iter().zip(gone) {
            assert_eq!(seen(s, run.run()).await.1[0].taken_back, gone, "round {round}");
        }
        assert!(!seen(s, elsewhere.run()).await.1[0].taken_back, "another repository");
        let next = opened(s, &about("conformance/same", scopes[named], 10 * round + 9)).await;
        // In the last round main's is still good.
        let left = (round == 4).then_some(held[0].1);
        assert_eq!(s.call(next, &test).await.expect("call").answer_from, left, "round {round}");
        for run in held.iter().map(|(run, _)| *run).chain([elsewhere, next]) {
            s.end(run, Ending::Cancelled, "").await.expect("end");
        }
    }
}

/// main's answer stays good when a pull request's own is taken back, and so does a copy of it there.
pub async fn a_good_answer_survives_a_take_back(s: &dyn Store) {
    let test = call("test", true, Some("survives"));
    let new = async |scope, files| opened(s, &about("conformance/survives", scope, files)).await;
    let (own, main) = (new(Scope::Pull(5), 1).await, new(Scope::Main, 2).await);
    let (wrong, good) = (s.call(own, &test).await.expect("call"), s.call(main, &test).await.expect("call"));
    for (held, job) in [(own, wrong.id), (main, good.id)] {
        s.finish(held, job, 1, &answer(Outcome::Passed)).await.expect("finish");
    }
    let user = new(Scope::Pull(5), 3).await;
    let copy = s.call(user, &test).await.expect("call");
    assert_eq!(copy.answer_from, Some(good.id));
    assert_eq!(s.take_back(wrong.id).await, Ok(vec![own.run()]));
    assert_eq!(seen(s, user.run()).await.1, std::slice::from_ref(&copy), "main's answer isn't the pull request's");
    // The other way round everything goes.
    assert_eq!(s.take_back(copy.id).await, Ok(vec![own.run(), main.run(), user.run()]));
    for held in [own, main, user] {
        s.end(held, Ending::Cancelled, "").await.expect("end");
    }
}

/// A repository that was deleted and made again has its name and not its answers; one with a new name keeps them.
pub async fn a_repository_is_its_number(s: &dyn Store) {
    let test = call("test", true, Some("name"));
    let first = about("conformance/name", Scope::Pull(5), 1);
    let held = opened(s, &first).await;
    let made = s.call(held, &test).await.expect("call");
    s.finish(held, made.id, 1, &answer(Outcome::Passed)).await.expect("finish");
    s.end(held, Ending::Done, "").await.expect("end");
    let with =
        |id, name: &str, files| NewRun { repository: Repository { id, name: name.to_owned() }, files: commit(files), ..first.clone() };
    let id = first.repository.id;
    assert_eq!(s.open(boot(s).await, &with(id, "conformance/renamed", 1)).await, Ok(Opened::Known(held.run())));
    for (run, from) in [(with(id + 1, "conformance/name", 1), None), (with(id, "conformance/renamed", 2), Some(made.id))] {
        let held = opened(s, &run).await;
        assert_eq!(seen(s, held.run()).await.0.about, run);
        assert_eq!(s.call(held, &test).await.expect("call").answer_from, from, "{run:?}");
        s.end(held, Ending::Cancelled, "").await.expect("end");
    }
}

pub async fn answers_go_to_whom_they_may(s: &dyn Store) {
    const MINE: &str = "conformance/share";
    let (main, five, six) = (Scope::Main, Scope::Pull(5), Scope::Pull(6));
    let mut files = 0;
    let mut version = 0;
    for (machine, from, to, user, shared) in [
        (true, main, five, MINE, true),
        (true, main, main, MINE, true),
        (true, five, five, MINE, true),
        (true, five, six, MINE, false),
        (true, five, main, MINE, false),
        (false, five, six, MINE, true),
        (false, five, main, MINE, true),
        (false, main, main, "conformance/other", false),
    ] {
        let case = format!("machine {machine}: {from} to {to} of {user}");
        version += 1;
        let test = call("test", machine, Some(&version.to_string()));
        files += 2;
        let source = opened(s, &about(MINE, from, files)).await;
        let made = s.call(source, &test).await.expect("call");
        s.finish(source, made.id, 1, &answer(Outcome::Passed)).await.expect("finish");

        let user = opened(s, &about(user, to, files + 1)).await;
        let got = s.call(user, &test).await.expect("call");
        assert_eq!((got.answer.is_some(), got.answer_from), (shared, shared.then_some(made.id)), "{case}");
        let other = call("lint", machine, Some(&version.to_string()));
        assert_eq!(s.call(user, &other).await.expect("call").answer_from, None, "{case}: another function has other inputs");
        s.end(source, Ending::Done, "").await.expect("end");
        s.end(user, Ending::Broken, "").await.expect("end");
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
            s.end(held, Ending::Cancelled, "").await.expect("end");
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
    s.end(held, Ending::Broken, "").await.expect("end");
}

pub async fn the_mek_before_cant_write(s: &dyn Store) {
    let run = about("conformance/restart", Scope::Main, 1);
    let old = opened(s, &run).await;
    let test = call("test", false, None);
    let job = s.call(old, &test).await.expect("call");
    let later = boot(s).await;
    let open = s.take_over(later).await.expect("take over").runs;
    let (new, found) = open.into_iter().find(|(held, _)| held.run() == old.run()).expect("the open run");
    assert_eq!((found.about, found.outcome), (run, None));
    let before = seen(s, old.run()).await;
    assert_eq!(s.call(old, &call("lint", false, None)).await, Err(Error::Lost));
    assert_eq!(s.finish(old, job.id, 1, &answer(Outcome::Failed)).await, Err(Error::Lost));
    assert_eq!(s.end(old, Ending::Cancelled, "").await, Err(Error::Lost));
    assert_eq!(seen(s, old.run()).await, before, "a mek that stops cancels nothing");
    assert_eq!(s.call(new, &test).await, Ok(job.clone()), "the program finds its job");
    s.finish(new, job.id, 1, &answer(Outcome::Passed)).await.expect("finish");
    s.end(new, Ending::Done, "").await.expect("end");
    s.told(new).await.expect("told");
    let open = s.take_over(boot(s).await).await.expect("take over").runs;
    assert!(open.iter().all(|(held, _)| held.run() != new.run()), "it is done");
}

/// A deploy, in which both meks run for a while: what the old one opens goes to the new one at its next look, and
/// nothing goes back.
pub async fn only_a_later_mek_takes_over(s: &dyn Store) {
    let (old, new) = (boot(s).await, boot(s).await);
    assert!(new > old);
    let run = |files| about("conformance/deploy", Scope::Main, files);
    let open = async |boot, files| match s.open(boot, &run(files)).await.expect("open") {
        Opened::New(held) => held,
        known => panic!("{known:?}"),
    };
    let taken = async |boot| {
        let open = s.take_over(boot).await.expect("take over");
        let mine = open.runs.into_iter().filter(|(_, run)| run.about.repository == repository("conformance/deploy"));
        mine.map(|(held, _)| held).collect::<Vec<_>>()
    };
    let runs = |held: &[Held]| held.iter().map(|h| h.run()).collect::<Vec<_>>();
    let (first, mine) = (open(old, 1).await, open(new, 2).await);
    let found = taken(new).await;
    assert_eq!(runs(&found), [first.run(), mine.run()], "and its own, as they were");
    assert_eq!(found[1], mine);
    let late = open(old, 3).await;
    assert_eq!(taken(old).await, [late], "only its own, not a later mek's");
    assert_eq!(s.end(first, Ending::Cancelled, "").await, Err(Error::Lost));
    let found = taken(new).await;
    assert_eq!(runs(&found), [first.run(), mine.run(), late.run()]);
    assert_eq!(taken(old).await, []);
    for held in found {
        s.end(held, Ending::Cancelled, "").await.expect("still its own");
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
    s.end(held, Ending::Done, "").await.expect("end");
}

pub async fn many_at_once_agree(s: &Arc<dyn Store>) {
    async fn all<T: Send + 'static, F: Future<Output = T> + Send + 'static>(
        work: impl Fn(Arc<dyn Store>) -> F,
        s: &Arc<dyn Store>,
    ) -> Vec<T> {
        let tasks: JoinSet<T> = (0..8).map(|_| work(s.clone())).collect();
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
    let rights: Vec<Held> = taken.into_iter().flat_map(|found| found.runs).map(|(h, _)| h).filter(|h| h.run() == held.run()).collect();
    assert_ne!(rights, [], "somebody has it");
    let mut last = 0;
    for right in rights {
        match s.call(right, &call("lint", false, None)).await {
            Ok(_) => last += 1,
            Err(e) => assert_eq!(e, Error::Lost),
        }
    }
    assert_eq!(last, 1, "one of them has the run");
    for (held, run) in s.take_over(boot(&**s).await).await.expect("take over").runs {
        if run.about.repository == repository("conformance/many") {
            s.end(held, Ending::Cancelled, "").await.expect("end");
        }
    }
}

/// Runs take an answer at the moment it is taken back: whoever got it loses it too.
pub async fn no_copy_escapes_a_take_back(s: &Arc<dyn Store>) {
    for round in 0..8 {
        let test = call("test", false, Some(&format!("escape{round}")));
        let source = opened(&**s, &about("conformance/escape", Scope::Main, round)).await;
        let made = s.call(source, &test).await.expect("call");
        s.finish(source, made.id, 1, &answer(Outcome::Passed)).await.expect("finish");
        let mut copies = JoinSet::new();
        let mut held = vec![source];
        for n in 1..=6 {
            let run = opened(&**s, &about("conformance/escape", Scope::Pull(n), round)).await;
            held.push(run);
            let (s, test) = (s.clone(), test.clone());
            copies.spawn(async move { s.call(run, &test).await.expect("call") });
        }
        // After one of them, so that it meets the others.
        copies.join_next().await.expect("a copy").expect("no panic");
        s.take_back(made.id).await.expect("take back");
        copies.join_all().await;
        for run in held {
            for job in seen(&**s, run.run()).await.1 {
                assert!(job.taken_back || job.answer.is_none(), "round {round}: {job:?}");
            }
            s.end(run, Ending::Cancelled, "").await.expect("end");
        }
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
    /// Open runs that a mek found when it looked.
    pub found: usize,
    /// Answers that were taken back with at least one copy.
    pub taken_back: usize,
    /// Runs that passed at the end next to a job of before, which nobody will finish.
    pub left_behind: usize,
    /// Runs that had ended when a mek found them, and nobody had told.
    pub untold: usize,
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
const JOBS_END: &[Outcome] = &[
    Outcome::Passed,
    Outcome::Passed,
    Outcome::Passed,
    Outcome::Passed,
    Outcome::Passed,
    Outcome::Passed,
    Outcome::NoAnswer,
    Outcome::NoAnswer,
    Outcome::Failed,
];

/// What the model knows: how the store has to look, and who has which run.
struct Model<'a> {
    s: &'a dyn Store,
    name: &'a str,
    runs: All,
    holders: BTreeMap<RunId, Held>,
    /// What each run's program called for since its holder has it.
    called: BTreeMap<RunId, BTreeSet<JobId>>,
    boots: [Boot; 2],
    /// What each mek believes to have.
    meks: [BTreeMap<RunId, Held>; 2],
    reached: Reached,
}

/// Two meks on one store, each step one thing that one of them does: open a run, call, finish a job, take an answer
/// back, end a run, tell GitHub, look for runs, or crash and start again. A reply can be lost: then the mek asks again, or never
/// learns. After each step it looks at every run and says what is wrong, if anything is.
///
/// `name` is a repository that is new to the store, and no one else may take runs over meanwhile.
pub async fn replay(s: &dyn Store, name: &str, steps: &[u32]) -> Result<Reached, String> {
    let mut model = Model {
        s,
        name,
        runs: All::new(),
        holders: BTreeMap::new(),
        called: BTreeMap::new(),
        boots: [boot(s).await, boot(s).await],
        meks: Default::default(),
        reached: Reached::default(),
    };
    for (n, &step) in steps.iter().enumerate() {
        model.step(step).await.map_err(|what| format!("step {n}, {step:#010x}: {what}"))?;
    }
    model.finish_all().await?;
    Ok(model.reached)
}

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn expect<T: PartialEq + std::fmt::Debug>(what: &str, found: &T, expected: &T) -> Result<(), String> {
    if found == expected { Ok(()) } else { Err(format!("{what}: {found:?}, expected {expected:?}")) }
}

impl Model<'_> {
    async fn step(&mut self, step: u32) -> Result<(), String> {
        // Of eight replies one is lost and asked for again, and one is never seen.
        let (again, unseen) = (step.is_multiple_of(8), step % 8 == 1);
        let mek = pick(step, 3, 2);
        let (ends, tells) = (pick(step, 8, 16) == 15, pick(step, 8, 16) == 13);
        let mine = || self.meks[mek].values().copied();
        // An end goes to a run with all its answers, if there is one, or hardly any would be green.
        // And a message mostly to one that has ended.
        let ready = mine().find(|held| {
            pick(step, 20, 4) > 0 && (ends && self.all_answered(held.run()) || tells && self.runs[&held.run()].0.outcome.is_some())
        });
        let held = ready.or_else(|| mine().nth(pick(step, 4, self.meks[mek].len().max(1))));
        let before = self.runs.clone();
        match (pick(step, 8, 16), held) {
            (0, _) => {
                self.look(step, mek, again, unseen).await?;
                self.refresh().await?;
            }
            (1..=2, _) | (_, None) => {
                self.open(step, mek, again, unseen).await?;
                self.refresh().await?;
            }
            (14, _) => self.take_back(step, again).await?,
            (act, Some(held)) => {
                let wrote = match act {
                    3..=7 => self.call(step, held, again).await?,
                    8..=12 => self.finish(step, held, again).await?,
                    13 => self.tell(held, again).await?,
                    _ => self.end(step, held, again).await?,
                };
                let (mine, ended) = (self.holders.get(&held.run()) == Some(&held), before[&held.run()].0.outcome.is_some());
                let expected = if !mine {
                    Err(Error::Lost)
                } else if ended && act < 13 {
                    Err(Error::Ended)
                } else if !ended && act == 13 {
                    Err(crate::still_open(held.run()))
                } else {
                    Ok(())
                };
                expect("a write", &wrote, &expected)?;
                self.reached.lost += usize::from(!mine);
                self.refresh().await?;
                let changed = self.runs.iter().any(|(id, (run, jobs))| {
                    let (old, old_jobs) = &before[id];
                    let told = act == 13 && *id == held.run() && mine;
                    (&Run { told: run.told && !told, ..run.clone() }, jobs) != (&Run { told: old.told && !told, ..old.clone() }, old_jobs)
                });
                if (!mine || ended) && changed {
                    return Err("a run changed that mustn't".to_owned());
                }
            }
        }
        self.runs.values().find_map(|(run, jobs)| wrong(run, jobs, before.get(&run.id)?, &before)).map_or(Ok(()), Err)
    }

    fn all_answered(&self, run: RunId) -> bool {
        let (run, jobs) = &self.runs[&run];
        run.outcome.is_none() && !jobs.is_empty() && jobs.iter().all(|job| job.answer.is_some())
    }

    async fn refresh(&mut self) -> Result<(), String> {
        for (id, seen) in &mut self.runs {
            *seen = self.s.look(*id).await.map_err(text)?.ok_or(format!("run {id} is gone"))?;
        }
        Ok(())
    }

    /// Takes over what a mek may, and checks that it is every run of its own or of an earlier one that isn't done.
    async fn look(&mut self, step: u32, mek: usize, again: bool, unseen: bool) -> Result<(), String> {
        if pick(step, 12, 2) == 0 {
            self.meks[mek].clear();
            self.boots[mek] = self.s.boot().await.map_err(text)?;
        }
        let boot = self.boots[mek];
        let open = self.runs.values().filter(|(run, _)| !run.told).map(|(run, _)| run.id);
        let may: Vec<RunId> = open.filter(|id| self.holders[id].epoch <= boot.0).collect();
        let mut found = self.s.take_over(boot).await.map_err(text)?;
        if again {
            expect("asked again", &self.s.take_over(boot).await.map_err(text)?, &found)?;
        }
        found.runs.retain(|(_, run)| run.about.repository == repository(self.name));
        expect("the open runs", &found.runs.iter().map(|(held, _)| held.run()).collect(), &may)?;
        for (held, run) in found.runs {
            expect("a run that was found", &run, &self.runs[&run.id].0)?;
            if self.holders.insert(held.run(), held) != Some(held) {
                self.called.remove(&held.run());
                self.reached.found += 1;
                self.reached.untold += usize::from(run.outcome.is_some());
            }
            if !unseen {
                self.meks[mek].insert(held.run(), held);
            }
        }
        Ok(())
    }

    async fn open(&mut self, step: u32, mek: usize, again: bool, unseen: bool) -> Result<(), String> {
        let (which, boot) = (pick(step, 12, 12), self.boots[mek]);
        let scope = [Scope::Main, Scope::Pull(5), Scope::Pull(6)][which % 3];
        let new = about(self.name, scope, u8::try_from(which).expect("below 12"));
        let opened = self.s.open(boot, &new).await.map_err(text)?;
        let known = self.runs.values().map(|(run, _)| run).find(|run| run.about == new);
        let held = match (opened, known) {
            (Opened::New(held), None) => {
                self.holders.insert(held.run(), held);
                self.runs.insert(
                    held.run(),
                    (Run { id: held.run(), about: new.clone(), outcome: None, summary: None, told: false }, Vec::new()),
                );
                Some(held)
            }
            (opened, Some(run)) => {
                let held = self.holders[&run.id];
                let mine = !run.told && held.epoch == boot.0;
                expect("a known run", &opened, &if mine { Opened::Mine(held) } else { Opened::Known(run.id) })?;
                mine.then_some(held)
            }
            (opened, None) => return Err(format!("{opened:?}, and there is no such run")),
        };
        if again {
            let now = held.map_or(opened, Opened::Mine);
            expect("asked again", &self.s.open(boot, &new).await.map_err(text)?, &now)?;
        }
        self.meks[mek].extend(held.filter(|_| !unseen).map(|held| (held.run(), held)));
        Ok(())
    }

    async fn call(&mut self, step: u32, held: Held, again: bool) -> Result<Result<(), Error>, String> {
        let (function, machine) = [("plan", false), ("test", true), ("lint", true)][pick(step, 12, 3)];
        let version = ["1", "2"][pick(step, 16, 2)];
        let call = call(function, machine, (pick(step, 18, 8) > 0).then_some(version));
        let job = self.s.call(held, &call).await;
        if again {
            expect("asked again", &self.s.call(held, &call).await, &job)?;
        }
        Ok(job.map(|job| {
            self.reached.reused += usize::from(job.answer_from.is_some());
            self.called.entry(held.run()).or_default().insert(job.id);
        }))
    }

    async fn finish(&mut self, step: u32, held: Held, again: bool) -> Result<Result<(), Error>, String> {
        let jobs = &self.runs[&held.run()].1;
        // Without a job nothing can be finished, and what the store says is the same for any other write.
        let Some(job) = jobs.get(pick(step, 12, jobs.len().max(1))) else { return self.call(step, held, again).await };
        // Sometimes the machine of the attempt before.
        let attempt = if pick(step, 16, 4) == 0 { 1 } else { job.attempt };
        let answer = answer(JOBS_END[pick(step, 18, JOBS_END.len())]);
        let after = self.s.finish(held, job.id, attempt, &answer).await;
        if again {
            expect("asked again", &self.s.finish(held, job.id, attempt, &answer).await, &after)?;
        }
        Ok(after.map(|after| self.reached.second_attempts += usize::from(after.attempt > job.attempt)))
    }

    async fn tell(&mut self, held: Held, again: bool) -> Result<Result<(), Error>, String> {
        let told = self.s.told(held).await;
        if again {
            expect("asked again", &self.s.told(held).await, &told)?;
        }
        Ok(told)
    }

    /// Any answer that passed, of any run.
    async fn take_back(&mut self, step: u32, again: bool) -> Result<(), String> {
        let passed = |job: &Job| job.answer.as_ref().is_some_and(|a| a.outcome == Outcome::Passed);
        let all = || self.runs.values().flat_map(|(run, jobs)| jobs.iter().map(move |job| (run.about.scope, job)));
        let jobs: Vec<(Scope, &Job)> = all().filter(|(_, job)| passed(job)).collect();
        let Some(&(scope, job)) = jobs.get(pick(step, 12, jobs.len().max(1))) else { return Ok(()) };
        // Who may use the answer: the first one's scope says so.
        let first = job.answer_from.unwrap_or(job.id);
        let (whose, _) = all().find(|(_, job)| job.id == first).ok_or("a copy of nothing")?;
        let everyones = !job.machine || whose == Scope::Main;
        let same = |whose: Scope, other: &Job| {
            let inputs = other.id == job.id || (job.inputs.is_some() && other.inputs == job.inputs);
            passed(other) && inputs && (everyones || whose == scope)
        };
        let firsts = all().filter(|(whose, other)| same(*whose, other) && other.answer_from.is_none());
        let firsts: BTreeSet<JobId> = firsts.map(|(_, other)| other.id).collect();
        let mut expected = self.runs.clone();
        let (mut with, mut copies) = (Vec::new(), 0);
        for (run, jobs) in expected.values_mut() {
            for other in jobs.iter_mut().filter(|other| same(run.about.scope, other)) {
                // Asked again later, a newer answer stays.
                other.taken_back |= !job.taken_back && firsts.contains(&other.answer_from.unwrap_or(other.id));
                copies += usize::from(other.taken_back && other.answer_from.is_some());
                with.extend(other.taken_back.then_some(run.id));
            }
        }
        with.dedup();
        for _ in 0..=u8::from(again) {
            expect("the runs with the answer", &self.s.take_back(job.id).await.map_err(text)?, &with)?;
        }
        self.reached.taken_back += usize::from(copies > 0);
        self.refresh().await?;
        expect("what was taken back", &self.runs, &expected)
    }

    async fn end(&mut self, step: u32, held: Held, again: bool) -> Result<Result<(), Error>, String> {
        let endings = [Ending::Done, Ending::Done, Ending::Done, Ending::GaveUp, Ending::Broken, Ending::Cancelled];
        let ending = endings[pick(step, 12, endings.len())];
        let (before, jobs) = &self.runs[&held.run()];
        let outcome = before.outcome.unwrap_or_else(|| self.outcome(held.run(), jobs, ending));
        let ended = self.s.end(held, ending, "the end").await;
        if again {
            expect("asked again", &self.s.end(held, ending, "again").await, &ended)?;
        }
        match ended {
            Ok(run) => {
                expect("how it ended", &run.outcome, &Some(outcome))?;
                self.reached.passed += usize::from(before.outcome.is_none() && outcome == Outcome::Passed);
                Ok(Ok(()))
            }
            Err(e) => Ok(Err(e)),
        }
    }

    /// How a run has to end: the rule of docs/design.md in other words than the store's.
    fn outcome(&self, run: RunId, jobs: &[Job], ending: Ending) -> Outcome {
        let called = self.called.get(&run);
        let jobs: Vec<&Job> = jobs.iter().filter(|job| called.is_some_and(|c| c.contains(&job.id))).collect();
        let outcome = |job: &Job| job.answer.as_ref().map(|a| a.outcome);
        let good = |job: &&Job| outcome(job).is_some_and(Outcome::is_fine) && !job.taken_back;
        let code_failed = jobs.iter().any(|job| outcome(job) == Some(Outcome::Failed));
        match ending {
            Ending::Cancelled => Outcome::Cancelled,
            Ending::Done if !jobs.is_empty() && jobs.iter().all(good) => Outcome::Passed,
            _ if code_failed => Outcome::Failed,
            Ending::GaveUp => Outcome::NoAnswer,
            // What is wrong can come from the answer that isn't there.
            _ if jobs.iter().any(|job| outcome(job) == Some(Outcome::NoAnswer) || job.taken_back) => Outcome::NoAnswer,
            Ending::Done | Ending::Broken => Outcome::Failed,
        }
    }

    /// Whatever happened, a mek that starts can bring every open run to a green end, also if its program now makes
    /// other calls than before.
    async fn finish_all(&mut self) -> Result<(), String> {
        for (held, run) in self.s.take_over(boot(self.s).await).await.map_err(text)?.runs {
            if run.about.repository != repository(self.name) {
                continue;
            }
            if run.outcome.is_some() {
                self.s.told(held).await.map_err(text)?;
                continue;
            }
            let job = self.s.call(held, &call("another", false, None)).await.map_err(text)?;
            self.s.finish(held, job.id, 1, &answer(Outcome::Passed)).await.map_err(text)?;
            let run = self.s.end(held, Ending::Done, "").await.map_err(text)?;
            expect("a program that starts again", &run.outcome, &Some(Outcome::Passed))?;
            self.s.told(held).await.map_err(text)?;
            let (_, jobs) = seen(self.s, held.run()).await;
            self.reached.left_behind +=
                usize::from(jobs.iter().any(|j| j.answer.as_ref().is_some_and(|a| a.outcome == Outcome::Cancelled)));
        }
        self.refresh().await?;
        let untold: Vec<RunId> = self.runs.values().filter(|(run, _)| !run.told).map(|(run, _)| run.id).collect();
        expect("runs that stay pending on GitHub", &untold, &Vec::new())
    }
}

/// What no run may ever show, given how all of them were one step before.
fn wrong(run: &Run, jobs: &[Job], (run_before, jobs_before): &Seen, before: &All) -> Option<String> {
    let outcome = |job: &Job| job.answer.as_ref().map(|a| a.outcome);
    if (run_before.told && !run.told) || (run.told && run.outcome.is_none()) {
        return Some(format!("run {}: what was told doesn't fit", run.id));
    }
    let untold = |run: &Run| Run { told: false, ..run.clone() };
    if run_before.outcome.is_some() && (untold(run) != untold(run_before) || jobs.len() != jobs_before.len()) {
        return Some(format!("run {} changed after its end", run.id));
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
        let old = jobs_before.get(n);
        if let Some(old) = old
            && (old.id != job.id || old.attempt > job.attempt || (old.taken_back && !job.taken_back))
        {
            return wrong("a job lost what it had");
        }
        if let Some(old) = old.filter(|old| old.answer.is_some()) {
            if (&old.answer, old.answer_from, old.inputs) != (&job.answer, job.answer_from, job.inputs) {
                return wrong("an answer changed");
            }
        } else if let Some(from) = job.answer_from {
            let source = before.values().find_map(|(r, jobs)| jobs.iter().find(|j| j.id == from).map(|j| (r, j)));
            let may = source.is_some_and(|(r, j)| {
                let shared = !j.machine || r.about.scope == Scope::Main || r.about.scope == run.about.scope;
                let first = j.answer_from.is_none() && !j.taken_back;
                shared && first && j.answer == job.answer && j.inputs == job.inputs && j.inputs.is_some()
            });
            if !may || outcome(job) != Some(Outcome::Passed) {
                return wrong("an answer it may not have");
            }
        }
    }
    (jobs.len() < jobs_before.len()).then(|| format!("run {} lost a job", run.id))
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
                    ("an answer taken back with a copy", reached.taken_back),
                    ("a job left behind", reached.left_behind),
                    ("an end that nobody told", reached.untold),
                ] {
                    if times > 0 {
                        cx.collect(what);
                    }
                }
            })
            .cover("a write after the run was lost", 10.0)
            .cover("an answer reused", 5.0)
            .cover("a second attempt", 10.0)
            .cover("a green run", 3.0)
            .cover("an open run found at start", 10.0)
            .cover("an answer taken back with a copy", 1.0)
            .cover("a job left behind", 10.0)
            .cover("an end that nobody told", 5.0)
            .check();
        }
    }
}

//! Pipelines, run by mek's own runner: each program is a process of the real binary, and [`Desk`] stands in for what
//! mek's functions do. Nothing in `mek serve` runs pipelines yet.

mod hostile;
mod shaky;

use mek_core::cache::BoxFut;
use mek_core::clock::lock;
use mek_core::retry::Sleeper;
use mek_pipeline::{Asked, Ended, Host, Program, Runner, Settings};
use mek_runs::{Answer, Commit, Ending, Error, Inputs, Job, MemStore, NewRun, Opened, Outcome, Repository, Run, RunId, Scope, Store};
use serde_json::{Map, Value, json};
use shaky::Shaky;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, oneshot, watch};
use tokio::task::JoinHandle;

const PIPELINE: &str = "apps/mek/tests/pipelines/rust-build.js";

/// Every job of the example.
const JOBS: usize = 19;

/// What a pipeline's jobs do, by the test's word. It outlives a mek.
struct Desk {
    /// The program of each commit, by its first byte.
    code: Vec<String>,
    labels: Vec<&'static str>,
    /// Which of the plan's checks the change needs.
    needed: Vec<&'static str>,
    jobs: watch::Sender<BTreeMap<String, Work>>,
    /// What GitHub was told, each time.
    told: Mutex<Vec<(RunId, Outcome)>>,
    /// How often GitHub doesn't answer before it does.
    silent: AtomicUsize,
}

#[derive(Clone, Copy, Debug, Default)]
struct Work {
    /// How often the work was begun.
    begun: u32,
    ends: Option<Outcome>,
}

fn name(asked: &Asked) -> String {
    let path = asked.path.as_deref().unwrap_or_default();
    format!("{} {path} {}", asked.function, Value::Object(asked.options.clone()))
}

impl Desk {
    fn new(code: &str, needed: &[&'static str]) -> Arc<Desk> {
        Desk::with(vec![code.to_owned(); 20], needed)
    }

    fn with(code: Vec<String>, needed: &[&'static str]) -> Arc<Desk> {
        Arc::new(Desk {
            code,
            labels: Vec::new(),
            needed: needed.to_vec(),
            jobs: watch::Sender::default(),
            told: Mutex::default(),
            silent: AtomicUsize::new(0),
        })
    }

    fn end(&self, outcome: Outcome, pick: impl Fn(&str) -> bool) {
        self.jobs.send_modify(|jobs| {
            jobs.iter_mut().filter(|(name, work)| work.ends.is_none() && pick(name)).for_each(|(_, work)| work.ends = Some(outcome));
        });
    }

    async fn until(&self, what: &str, done: impl FnMut(&BTreeMap<String, Work>) -> bool) {
        let mut jobs = self.jobs.subscribe();
        let waited = tokio::time::timeout(Duration::from_secs(30), jobs.wait_for(done)).await.is_ok_and(|r| r.is_ok());
        assert!(waited, "waiting until {what}: {:#?}", self.jobs.borrow());
    }

    /// What was begun, without the plan.
    fn begun(&self) -> Vec<String> {
        self.jobs.borrow().keys().filter(|name| !name.starts_with("plan ")).cloned().collect()
    }
}

impl Host for Desk {
    fn program<'a>(&'a self, run: &'a Run) -> BoxFut<'a, Result<Program, Ended>> {
        let commit = usize::from_str_radix(&run.about.files.as_str()[..2], 16).expect("hex");
        let program = Program { code: self.code[commit].clone(), change: json!({ "labels": self.labels }) };
        Box::pin(std::future::ready(Ok(program)))
    }

    fn inputs<'a>(&'a self, _: &'a Run, _: &'a Asked) -> BoxFut<'a, Result<Option<Inputs>, String>> {
        Box::pin(std::future::ready(Ok(None)))
    }

    fn answer<'a>(&'a self, _: &'a Run, asked: &'a Asked) -> BoxFut<'a, Answer> {
        Box::pin(async move {
            let name = name(asked);
            self.jobs.send_modify(|jobs| jobs.entry(name.clone()).or_default().begun += 1);
            if asked.function == "plan" {
                let checks = asked.options.get("check").and_then(Value::as_object).cloned().unwrap_or_default();
                let decide =
                    |name: &String| (name.clone(), json!({ "run": self.needed.contains(&name.as_str()), "why": "the test says so" }));
                let plan: Map<String, Value> = checks.keys().map(decide).collect();
                return Answer::new(Outcome::Passed, Value::Object(plan), "planned").expect("an answer");
            }
            let outcome = if asked.path.as_deref() == Some("at-once.sh") {
                Outcome::Passed
            } else {
                let mut jobs = self.jobs.subscribe();
                let ended = jobs.wait_for(|jobs| jobs[&name].ends.is_some()).await.expect("the desk");
                ended[&name].ends.expect("ended")
            };
            let value = if outcome == Outcome::NoAnswer { Value::Null } else { json!({ "ok": outcome == Outcome::Passed }) };
            Answer::new(outcome, value, "").expect("an answer")
        })
    }

    fn tell<'a>(&'a self, run: &'a Run) -> BoxFut<'a, Result<(), String>> {
        let silent = self.silent.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok();
        if !silent {
            lock(&self.told).push((run.id, run.outcome.expect("it has ended")));
        }
        Box::pin(std::future::ready(if silent { Err("GitHub doesn't answer".to_owned()) } else { Ok(()) }))
    }
}

/// Sleeps until the test says so.
#[derive(Clone, Default)]
struct Gate(Arc<Notify>);

impl Sleeper for Gate {
    async fn sleep(&self, _: Duration) {
        self.0.notified().await;
    }
}

fn settings() -> Settings {
    Settings::new(env!("CARGO_BIN_EXE_mek").into())
}

/// One mek, from its start to its stop.
struct Mek {
    runner: Arc<Runner<Gate>>,
    gate: Gate,
    store: Arc<dyn Store>,
    stop: oneshot::Sender<()>,
    stopped: JoinHandle<()>,
}

impl Mek {
    fn start(store: Arc<dyn Store>, desk: Arc<Desk>, settings: Settings) -> Mek {
        let gate = Gate::default();
        let runner = Arc::new(Runner::new(store.clone(), desk, settings, gate.clone()));
        let (stop, stopping) = oneshot::channel();
        let running = runner.clone();
        let stopped = tokio::spawn(async move {
            running
                .run(async {
                    let _ = stopping.await;
                })
                .await;
        });
        Mek { runner, gate, store, stop, stopped }
    }

    /// As soon as mek is ready for it, and again when a reply is lost, as GitHub's delivery is.
    async fn open(&self, files: u8) -> RunId {
        let about = about(files);
        let opened = async {
            loop {
                match self.runner.open(&about).await {
                    Ok(id) => return id,
                    Err(Error::Store(_)) => tokio::task::yield_now().await,
                    Err(e) => panic!("{e}"),
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(30), opened).await.expect("mek is ready")
    }

    async fn look(&self, run: RunId) -> (Run, Vec<Job>) {
        self.store.look(run).await.expect("look").expect("the run")
    }

    async fn until(&self, run: RunId, what: &str, done: impl Fn(&Run, &[Job]) -> bool) -> (Run, Vec<Job>) {
        let looked = async {
            loop {
                let (run, jobs) = self.look(run).await;
                if done(&run, &jobs) {
                    return (run, jobs);
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        };
        if let Ok(seen) = tokio::time::timeout(Duration::from_secs(60), looked).await {
            return seen;
        }
        panic!("waiting until {what}: {:#?}", self.look(run).await);
    }

    async fn ended(&self, run: RunId) -> (Outcome, String, Vec<Job>) {
        let (run, jobs) = self.until(run, "it has ended and GitHub knows", |run, _| run.told).await;
        (run.outcome.expect("ended"), run.summary.unwrap_or_default(), jobs)
    }

    async fn stop(self) {
        let _ = self.stop.send(());
        self.stopped.await.expect("mek stops");
    }
}

fn about(files: u8) -> NewRun {
    let repository = Repository { id: 1, name: "a/b".to_owned() };
    let files = Commit::new(&format!("{files:02x}").repeat(20)).expect("a commit");
    NewRun { repository, scope: Scope::Pull(5), files, head: None, round: 1 }
}

fn mem() -> Arc<dyn Store> {
    Arc::new(MemStore::default())
}

fn pipeline() -> String {
    crate::repo_file(PIPELINE)
}

/// One program on a mek of its own, whose jobs end as the test says.
async fn played(code: &str, ends: Outcome) -> (Outcome, String, Vec<Job>) {
    let desk = Desk::new(code, &["rust"]);
    let mek = Mek::start(mem(), desk.clone(), settings());
    let run = mek.open(1).await;
    let mut jobs = desk.jobs.subscribe();
    let ended = tokio::select! {
        ended = mek.ended(run) => ended,
        () = async {
            // Also one that was begun before this looks.
            while jobs.wait_for(|jobs| jobs.values().any(|work| work.ends.is_none())).await.is_ok() {
                desk.end(ends, |_| true);
            }
        } => unreachable!("the desk stays"),
    };
    mek.stop().await;
    ended
}

#[tokio::test]
async fn the_example_runs_every_check_for_a_rust_change() {
    let desk = Desk::new(&pipeline(), &["rust", "loom"]);
    let mek = Mek::start(mem(), desk.clone(), settings());
    let run = mek.open(1).await;
    // Every one but TLC, which this change doesn't need: all at once, none waits for another.
    desk.until("17 jobs and the plan are begun", |jobs| jobs.len() == 18).await;
    let begun = desk.begun();
    for name in ["test ", "docs ", "repoRules ", "lockRules ", "publicApi ", r#"script scripts/verify.sh {"args":["--require","loom"]"#] {
        assert!(begun.iter().any(|job| job.starts_with(name)), "{name} in {begun:#?}");
    }
    assert_eq!(begun.iter().filter(|job| job.starts_with("lint ")).count(), 4);
    desk.end(Outcome::Passed, |_| true);
    let (outcome, summary, jobs) = mek.ended(run).await;
    assert_eq!((outcome, jobs.len()), (Outcome::Passed, JOBS), "{summary}");
    mek.stop().await;
}

#[tokio::test]
async fn the_example_compiles_nothing_for_a_docs_change() {
    let mut desk = Desk::new(&pipeline(), &[]);
    Arc::get_mut(&mut desk).expect("the only one").labels = vec!["breaking-change"];
    let mek = Mek::start(mem(), desk.clone(), settings());
    let run = mek.open(1).await;
    desk.until("9 jobs and the plan are begun", |jobs| jobs.len() == 10).await;
    desk.end(Outcome::Passed, |_| true);
    let (outcome, summary, jobs) = mek.ended(run).await;
    assert_eq!((outcome, jobs.len()), (Outcome::Passed, JOBS - 1), "{summary}");
    let begun = desk.begun();
    assert!(!begun.iter().any(|job| ["lint ", "docs ", "test ", "publicApi "].iter().any(|name| job.starts_with(name))), "{begun:#?}");
    let skipped =
        jobs.iter().filter(|job| job.answer.as_ref().is_some_and(|a| a.outcome == Outcome::Skipped && a.summary == "the test says so"));
    assert_eq!(skipped.count(), 8);
    mek.stop().await;
}

/// The program runs again from its first line and gets the jobs it has. What had ended isn't done again, and a
/// deploy at any point changes nothing about the end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_at_any_point_begins_nothing_twice_on_test_backend() {
    let db = crate::test_database().await;
    let (store, points) = match &db {
        None => (mem(), (0..=17).collect::<Vec<_>>()),
        #[cfg(feature = "postgres")]
        Some(db) => {
            crate::test_migrator(Some(db)).up_all().await.expect("migrate");
            let store = mek_runs::PgStore::new(mek_db::pg::pool(db.url(), 4).expect("pool"));
            (Arc::new(store) as Arc<dyn Store>, vec![0, 9, 17])
        }
        #[cfg(not(feature = "postgres"))]
        Some(never) => match *never {},
    };
    for point in points {
        let desk = Desk::new(&pipeline(), &["rust", "loom"]);
        let mek = Mek::start(store.clone(), desk.clone(), settings());
        let run = mek.open(point).await;
        desk.until("all are begun", |jobs| jobs.len() == 18).await;
        let first: Vec<String> = desk.begun().into_iter().take(point.into()).collect();
        desk.end(Outcome::Passed, |name| first.iter().any(|f| f == name));
        let answered = |jobs: &[Job]| jobs.iter().filter(|job| job.answer.is_some()).count();
        // With the plan, and TLC, which is skipped.
        let before = mek.until(run, "they have ended", |_, jobs| answered(jobs) == usize::from(point) + 2).await;
        mek.stop().await;

        // A job can end while no mek is there to hear it.
        desk.end(Outcome::Passed, |name| name.starts_with("test "));
        let mek = Mek::start(store.clone(), desk.clone(), settings());
        desk.until("the others are begun again", |jobs| jobs.values().map(|w| w.begun).sum::<u32>() == 18 + 17 - u32::from(point)).await;
        desk.end(Outcome::Passed, |_| true);
        let (outcome, summary, after) = mek.ended(run).await;
        assert_eq!(outcome, Outcome::Passed, "after {point} jobs: {summary}");
        let ids = |jobs: &[Job]| jobs.iter().map(|job| job.id).collect::<Vec<_>>();
        assert_eq!((ids(&after), after.len()), (ids(&before.1), JOBS), "the same jobs");
        for (name, work) in desk.jobs.borrow().iter() {
            let done = first.contains(name) || name.starts_with("plan ");
            assert_eq!(work.begun, if done { 1 } else { 2 }, "after {point} jobs: {name}");
        }
        mek.stop().await;
    }
}

/// Whichever reply of the store gets lost, the run ends as it should, and nobody has to start mek again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn any_reply_of_the_store_can_be_lost() {
    const CODE: &str = "await script('at-once.sh'); await Promise.all([script('at-once.sh', { args: ['2'] }), script('at-once.sh')])";
    let mut replies = 0;
    loop {
        let store = Arc::new(Shaky::new(replies));
        let mek = Mek::start(store.clone(), Desk::new(CODE, &[]), settings());
        let run = tokio::select! {
            run = mek.open(1) => run,
            // Time passes whenever mek waits for it.
            () = async { loop { mek.gate.0.notify_one(); tokio::time::sleep(Duration::from_millis(1)).await } } => unreachable!(),
        };
        let (outcome, summary, jobs) = tokio::select! {
            ended = mek.ended(run) => ended,
            () = async { loop { mek.gate.0.notify_one(); tokio::time::sleep(Duration::from_millis(1)).await } } => unreachable!(),
        };
        assert_eq!((outcome, jobs.len()), (Outcome::Passed, 2), "reply {replies} lost: {summary}");
        mek.stop().await;
        if !store.lost() {
            break;
        }
        replies += 1;
    }
    // A boot, an open, a look, two jobs with a call and an answer each, the end, and that it was told.
    assert!(replies >= 9, "{replies}");
}

/// mek dies, or GitHub is down, after the end of a run: the check on GitHub must not stay pending.
#[tokio::test]
async fn github_learns_the_end_also_after_a_restart() {
    let (store, desk) = (mem(), Desk::new("await script('at-once.sh')", &[]));
    desk.silent.store(usize::MAX, Ordering::SeqCst);
    let mek = Mek::start(store.clone(), desk.clone(), settings());
    let run = mek.open(1).await;
    mek.until(run, "it has ended", |run, _| run.outcome.is_some()).await;
    mek.stop().await;
    assert!(!store.look(run).await.expect("look").expect("the run").0.told);

    // The next one meets a GitHub that comes back later. It tells it once and runs nothing again.
    desk.silent.store(1, Ordering::SeqCst);
    let mek = Mek::start(store, desk.clone(), settings());
    let ended = async { mek.ended(run).await };
    let (outcome, _, _) = tokio::select! {
        ended = ended => ended,
        () = async { loop { mek.gate.0.notify_one(); tokio::time::sleep(Duration::from_millis(1)).await } } => unreachable!(),
    };
    assert_eq!(outcome, Outcome::Passed);
    assert_eq!(*lock(&desk.told), [(run, Outcome::Passed)]);
    assert_eq!(desk.jobs.borrow().values().map(|work| work.begun).sum::<u32>(), 1);
    mek.stop().await;
}

/// During a deploy the old mek can open a run after the new one has looked. Nobody would run it.
#[tokio::test]
async fn mek_looks_twice_for_runs_of_the_mek_before_it() {
    let store = mem();
    let old = store.boot().await.expect("boot");
    let mek = Mek::start(store.clone(), Desk::new("await script('at-once.sh')", &[]), settings());
    // Ready, and so it has looked once: this run is there only to wait for that.
    let first = mek.open(1).await;
    assert_eq!(mek.ended(first).await.0, Outcome::Passed);

    let Ok(Opened::New(late)) = store.open(old, &about(2)).await else { panic!("a new run") };
    assert_eq!(mek.runner.open(&about(2)).await, Ok(late.run()), "the old mek still has it");
    assert_eq!(mek.look(late.run()).await.0.outcome, None);
    mek.gate.0.notify_one();
    assert_eq!(mek.ended(late.run()).await.0, Outcome::Passed);
    mek.stop().await;
}

/// The verdict is mek's: no program is green by what it says, and nobody's machine makes it red.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_is_green_red_and_neither() {
    use Outcome::{Failed, NoAnswer, Passed};
    for (code, ends, outcome, why) in [
        ("await test()", Passed, Passed, "1 jobs passed"),
        ("await test(); await test()", Passed, Passed, "1 jobs passed"),
        ("const job = test(); await lint(); await job", Passed, Passed, "2 jobs passed"),
        ("await Promise.allSettled([test(), lint()])", Passed, Passed, "2 jobs passed"),
        ("await test().then((answer) => lint({ features: String(answer.ok) })).finally(() => {})", Passed, Passed, "2 jobs passed"),
        ("const { rust } = await plan({ check: { rust: {}, web: {} } }); await test({ when: rust })", Passed, Passed, "2 jobs passed"),
        ("const { web } = await plan({ check: { web: {} } }); await test({ when: web })", Passed, Passed, "2 jobs passed"),
        // The program ends well and says nothing about its failed job.
        ("await test(); return 'fine'", Failed, Failed, "Failed: test"),
        ("try { await test() } catch {}; await script('at-once.sh')", Failed, Failed, "Failed: test"),
        // Nothing was asked.
        ("return 'fine'", Passed, Failed, "called for nothing"),
        ("", Passed, Failed, "Code cannot be empty"),
        ("await plan({ check: { rust: {} } })", Passed, Failed, "called for nothing"),
        // A forgotten `await`, whether or not the job ends before the program does.
        ("test(); return 'fine'", Passed, Failed, "didn't wait for: test"),
        ("script('at-once.sh'); await test()", Passed, Failed, "didn't wait for: script"),
        (
            "script('at-once.sh'); for (const n of '12345') await script('at-once.sh', { args: [n] })",
            Passed,
            Failed,
            "didn't wait for: script",
        ),
        ("const all = [test(), lint()]; await all[0]", Passed, Failed, "didn't wait for: lint"),
        // A refused call, also if the program hides it.
        ("await test({ version: '1.0' })", Passed, Failed, "no option `version`"),
        ("await test(); try { await lint({ version: '1.0' }) } catch {}", Passed, Failed, "no option `version`"),
        ("lint({ version: '1.0' }); await test()", Passed, Failed, "no option `version`"),
        ("const needs = await plan({ check: { rust: {} } }); await test({ when: needs.web })", Passed, Failed, "`when` has no value"),
        ("await test({ features: () => 1 })", Passed, Failed, "contains a function"),
        ("await script({ run: 'curl' })", Passed, Failed, "name a file of the repository"),
        ("await __call(1, 'steal', [])", Passed, Failed, "by their names"),
        // It is a program after all.
        ("await test(); throw new Error('no')", Passed, Failed, "no"),
        ("await test(); const x = ;", Passed, Failed, "The pipeline failed"),
        // Nobody knows, so neither: also if the program then trips over the answer that isn't there.
        ("await test()", NoAnswer, NoAnswer, "isn't the code's fault: test"),
        ("const { ok } = await test()", NoAnswer, NoAnswer, "isn't the code's fault: test"),
        ("await test({ version: '1.0' }).catch(() => {}); await test()", NoAnswer, NoAnswer, "no option `version`"),
        // But a job that failed says enough.
        ("await test(); throw new Error('no')", Failed, Failed, "Failed: test"),
    ] {
        let (found, summary, _) = played(code, ends).await;
        assert_eq!(found, outcome, "{code}: {summary}");
        assert!(summary.contains(why), "{code}: {summary}");
    }
}

/// The same call is the same job also while it runs. `test()` and `test({})` are two calls: mek doesn't know that they
/// mean the same.
#[tokio::test]
async fn the_same_call_twice_is_done_once() {
    let desk = Desk::new("await Promise.all([test(), test(), test({})])", &[]);
    let mek = Mek::start(mem(), desk.clone(), settings());
    let run = mek.open(1).await;
    let begun = |jobs: &BTreeMap<String, Work>| jobs.values().map(|work| work.begun).sum::<u32>();
    desk.until("both are begun", |jobs| begun(jobs) >= 2).await;
    desk.end(Outcome::Passed, |_| true);
    let (outcome, summary, jobs) = mek.ended(run).await;
    assert_eq!((outcome, jobs.len()), (Outcome::Passed, 2), "{summary}");
    assert_eq!(begun(&desk.jobs.borrow()), 2);
    mek.stop().await;
}

/// A run ends, whatever the program waits for.
#[tokio::test]
async fn a_run_has_a_limit_of_time() {
    for (code, outcome) in [("await test()", Outcome::NoAnswer), ("await new Promise(() => {})", Outcome::Failed)] {
        let settings = Settings { whole_run: Duration::from_millis(1500), ..settings() };
        let mek = Mek::start(mem(), Desk::new(code, &[]), settings);
        let run = mek.open(1).await;
        let (found, summary, _) = mek.ended(run).await;
        assert_eq!(found, outcome, "{code}: {summary}");
        mek.stop().await;
    }
}

/// Ends a run whose program isn't there, or can't be had now.
#[tokio::test]
async fn a_run_without_a_program_ends() {
    struct None(Ending);
    impl Host for None {
        fn program<'a>(&'a self, _: &'a Run) -> BoxFut<'a, Result<Program, Ended>> {
            Box::pin(std::future::ready(Err(Ended::new(self.0, "there is none"))))
        }
        fn inputs<'a>(&'a self, _: &'a Run, _: &'a Asked) -> BoxFut<'a, Result<Option<Inputs>, String>> {
            unreachable!("there is no program")
        }
        fn answer<'a>(&'a self, _: &'a Run, _: &'a Asked) -> BoxFut<'a, Answer> {
            unreachable!("there is no program")
        }
        fn tell<'a>(&'a self, _: &'a Run) -> BoxFut<'a, Result<(), String>> {
            Box::pin(std::future::ready(Ok(())))
        }
    }
    for (ending, outcome) in [(Ending::Broken, Outcome::Failed), (Ending::GaveUp, Outcome::NoAnswer)] {
        let store = mem();
        let runner = Runner::new(store.clone(), Arc::new(None(ending)), settings(), Gate::default());
        let ended = async {
            loop {
                if let Ok(id) = runner.open(&about(1)).await
                    && let Ok(Some((run, _))) = store.look(id).await
                    && run.told
                {
                    return run;
                }
                tokio::task::yield_now().await;
            }
        };
        let run = tokio::select! {
            run = ended => run,
            () = runner.run(std::future::pending()) => unreachable!(),
        };
        assert_eq!((run.outcome, run.summary.as_deref()), (Some(outcome), Some("there is none")));
    }
}

#[test]
fn the_design_shows_the_pipeline_that_runs() {
    let shown = format!("```js\n{}```\n", pipeline());
    assert!(crate::repo_file("docs/design.md").contains(&shown), "docs/design.md must show {PIPELINE} as it is");
}

//! Programs of strangers. Each must end, and nothing else with it.

use super::{Desk, JOBS, Mek, mem, pipeline, settings};
use mek_runs::Outcome;

/// What the interpreter stops by itself, and what only the process holds.
const PROGRAMS: &[(&str, &str, &str)] = &[
    ("an endless loop", "while (true) {}", "StepExceeded"),
    ("endless work between waits", "const f = () => Promise.resolve().then(f); await f()", ""),
    ("memory", "const a = []; while (true) a.push('x'.repeat(1000) + a.length)", "MemoryLimitExceeded"),
    ("a huge string", "let s = 'x'; while (true) s += s", ""),
    ("a huge string at once", "return 'x'.repeat(2 ** 29).length", ""),
    ("deep recursion", "const f = () => f() + 1; return f()", ""),
    ("deep data", "let a = []; for (let i = 0; i < 200000; i++) a = [a]; return JSON.stringify(a)", ""),
    ("deep source", DEEP, ""),
    ("a regular expression that never ends", "return /(a|a)*b/.test('a'.repeat(40))", "computed for more than a second"),
    (
        "a search that takes minutes",
        "const s = Array(1e6).fill(1); let n = 0; for (let i = 0; i < 9e5; i++) n += s.indexOf(2); return n",
        "",
    ),
    (
        "many calls at once",
        "await Promise.all(Array.from({ length: 1e5 }, (_, i) => script('at-once.sh', { args: [String(i)] })))",
        "more than 200 calls",
    ),
    ("many jobs", "await Promise.all(Array.from({ length: 100 }, (_, i) => script('at-once.sh', { args: [String(i)] })))", "at most 40"),
    ("the same call for ever", "while (true) await script('at-once.sh')", "more than 200 calls"),
    ("a call with a huge argument", "await script('a.sh', { args: ['x'.repeat(1e6)] })", "over 64 KiB"),
    ("a call with a huge name", "await test({ ['x'.repeat(6e4)]: 1 })", "no option `xxx"),
    ("deep arguments", "let a = []; for (let i = 0; i < 500; i++) a = [a]; await script('a.sh', { args: a })", ""),
    ("a log without an end", "for (let i = 0; i < 1e5; i++) console.log('x'.repeat(100))", ""),
    ("a huge error", "throw new Error('x'.repeat(5e6))", ""),
    ("the network", "await fetch('https://example.com')", "fetch"),
    ("the environment", "return process.env.DATABASE_URL", "process"),
    ("a module", "await import('fs')", ""),
    ("the clock", "return Date.now()", "no clock"),
    ("chance", "return Math.random()", "no random numbers"),
];

/// Linux only: macOS doesn't count a process's memory, so there these take gigabytes for a moment.
const HEAVY: &[(&str, &str, &str)] = &[
    ("a replacement", "return 'a'.repeat(1e6).replaceAll('a', 'b'.repeat(1e6)).length", "more than 128 MiB"),
    ("groups", "return /((((a|b))))*c/.test('ab'.repeat(4e6))", "more than 128 MiB"),
    (
        "many calls with large arguments",
        "const s = 'x'.repeat(1e6); await Promise.all(Array.from({ length: 1e4 }, (_, i) => script('a.sh', { args: [s, i] })))",
        "",
    ),
    ("a log of megabytes", "while (true) console.log('x'.repeat(1e6))", ""),
];

const DEEP: &str = "DEEP";

/// The processes that this one started for programs, with their number.
fn programs() -> Vec<u32> {
    let all = std::process::Command::new("ps").args(["-axo", "pid=,ppid=,args="]).output().expect("ps");
    let all = String::from_utf8_lossy(&all.stdout).into_owned();
    let mine = all.lines().filter_map(|line| {
        let mut words = line.split_whitespace();
        let (pid, parent) = (words.next()?.parse().ok()?, words.next()?);
        (parent == std::process::id().to_string() && line.contains(mek_pipeline::COMMAND)).then_some(pid)
    });
    mine.collect()
}

/// All of them on one mek, while it runs a good pipeline from before the first to after the last.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hostile_program_ends_itself_and_nothing_else() {
    let heavy = if cfg!(target_os = "linux") { HEAVY } else { &[] };
    let hostile: Vec<_> = PROGRAMS.iter().chain(heavy).collect();
    let code = |code: &str| if code == DEEP { format!("return {}{}", "[".repeat(30_000), "]".repeat(30_000)) } else { code.to_owned() };
    let desk = Desk::with([pipeline()].into_iter().chain(hostile.iter().map(|(_, c, _)| code(c))).collect(), &["rust", "loom"]);
    let mek = Mek::start(mem(), desk.clone(), settings());
    let good = mek.open(0).await;
    desk.until("the good one has begun", |jobs| jobs.len() == 18).await;

    let mut runs = Vec::new();
    for n in 1..=hostile.len() {
        runs.push(mek.open(u8::try_from(n).expect("few")).await);
    }
    for (run, (what, _, why)) in runs.into_iter().zip(hostile) {
        let (outcome, summary, jobs) = mek.ended(run).await;
        assert_eq!(outcome, Outcome::Failed, "{what}: {summary}");
        assert!(summary.contains(why), "{what}: {}", summary.chars().take(2000).collect::<String>());
        assert!(jobs.len() <= mek_runs::MAX_JOBS, "{what}");
    }

    assert_eq!(mek.look(good).await.0.outcome, None);
    desk.end(Outcome::Passed, |_| true);
    let (outcome, summary, jobs) = mek.ended(good).await;
    assert_eq!((outcome, jobs.len()), (Outcome::Passed, JOBS), "{summary}");
    mek.stop().await;
    let gone = || programs().is_empty().then_some(());
    let (clock, sleeper) = (mek_core::clock::System, mek_client::TokioSleeper);
    mek_core::wait::until(&clock, &sleeper, "no process is left", mek_core::wait::Budget::TEST, gone).await.expect("gone");
}

/// What the process of a program has: no secret, no file, and the kernel's limits.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_program_has_no_secret_and_nothing_open() {
    let desk = Desk::new("await test()", &[]);
    let mek = Mek::start(mem(), desk.clone(), settings());
    let run = mek.open(1).await;
    desk.until("it waits", |jobs| !jobs.is_empty()).await;
    let [pid] = programs()[..] else { panic!("{:?}", programs()) };
    let read = |name: &str| std::fs::read_to_string(format!("/proc/{pid}/{name}")).expect(name);
    assert!(std::env::vars_os().count() > 0);
    assert_eq!(read("environ"), "");
    let limits = read("limits");
    let limit = |name: &str| {
        let line = limits.lines().find(|line| line.starts_with(name)).unwrap_or_else(|| panic!("{name}: {limits}"));
        line.strip_prefix(name).expect("the name").split_whitespace().take(2).map(str::to_owned).collect::<Vec<_>>()
    };
    let mib = (128 << 20).to_string();
    for (name, expected) in [
        ("Max cpu time", ["1", "2"]),
        ("Max data size", [&mib, &mib]),
        ("Max file size", ["0", "0"]),
        ("Max core file size", ["0", "0"]),
        ("Max open files", ["0", "0"]),
    ] {
        assert_eq!(limit(name), expected, "{name}");
    }
    let open = std::fs::read_dir(format!("/proc/{pid}/fd"))
        .expect("fd")
        .map(|entry| std::fs::read_link(entry.expect("an entry").path()).expect("a link").display().to_string());
    let files: Vec<String> = open.filter(|to| !to.starts_with("pipe:") && !to.starts_with("anon_inode:") && to != "/dev/null").collect();
    assert_eq!(files, Vec::<String>::new());
    desk.end(Outcome::Passed, |_| true);
    assert_eq!(mek.ended(run).await.0, Outcome::Passed);
    mek.stop().await;
}

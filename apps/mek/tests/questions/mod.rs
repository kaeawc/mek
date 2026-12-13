//! The commands that ask about CI, as a person and an agent run them: the built program, a GitHub on
//! localhost and a stand-in for `gh`. The program gets an environment of its own, so it can't find the
//! machine's real token.
#![cfg(unix)]

use mek_cli::fake::{FakeServer, Reply, Request};
use mek_testkit::Scratch;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{BufRead as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;

const STORED: &str = "stored-by-gh";

/// A run that failed, its jobs, and a log that also tries to take over the terminal.
fn github(request: &Request, own: &str) -> Reply {
    let run = |id: u64, conclusion: &str| {
        json!({
            "id": id, "name": "CI", "display_title": "Fix \u{1b}]0;title\u{7}it", "event": "push", "status": "completed",
            "conclusion": conclusion, "head_branch": "main", "head_sha": "a".repeat(40), "html_url": format!("https://{own}/o/r/actions/runs/{id}"),
        })
    };
    match request.path.split('?').next().unwrap_or_default() {
        "/api/v3/repos/o/r/actions/runs" => Reply::json(&json!({"workflow_runs": [run(7, "failure"), run(8, "success")]})),
        "/api/v3/repos/o/r/actions/runs/7" => Reply::json(&run(7, "failure")),
        "/api/v3/repos/o/r/actions/runs/7/rerun-failed-jobs" if request.method == "POST" => Reply::status(403),
        "/api/v3/repos/o/r/actions/runs/8" => Reply::json(&run(8, "success")),
        "/api/v3/repos/o/r/actions/runs/7/jobs" => Reply::json(&json!({"jobs": [{
            "id": 9, "name": "check", "status": "completed", "conclusion": "failure", "steps": [{"name": "Tests", "conclusion": "failure"}],
        }]})),
        "/api/v3/repos/o/r/actions/runs/8/jobs" => Reply::json(&json!({"jobs": []})),
        "/api/v3/repos/o/r/actions/jobs/9/logs" => {
            Reply::text("##[group]Run tests\nok\n\x1b[31merror\x1b[0m: it broke\n##[error]Process completed with exit code 1.\n")
        }
        _ => Reply::status(404),
    }
}

/// A checkout of `o/r` on the server at `address`, and a `gh` beside it that has a token for that host.
fn checkout(address: &str) -> Scratch {
    let dir = Scratch::new("questions");
    super::git(&dir, &["init", "-q"]);
    super::git(&dir, &["remote", "add", "origin", &format!("http://{address}/o/r.git")]);
    // As the real one, it prefers a variable to what it stored, whatever host it is asked about.
    // And as it does for `x.github.com`, it gives a token for a host that nobody signed in to.
    let gh = format!(
        "#!/bin/sh\n[ \"$*\" = 'config get user --host {address}' ] && exec echo someone\n\
         [ \"$1 $2\" = 'auth token' ] && exec printf '%s\\n' \"${{GH_ENTERPRISE_TOKEN:-{STORED}}}\"\nexit 1\n"
    );
    let path = dir.join("gh");
    std::fs::write(&path, gh).expect("write gh");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    dir
}

fn mek(dir: &Scratch, args: &[&str], vars: &[(&str, &str)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_mek"));
    // gh's stand-in first; git where the system has it.
    let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap_or_default());
    command.env_clear().env("PATH", path).env("HOME", dir.path()).envs(vars.iter().copied()).current_dir(dir).args(args);
    command
}

async fn run(dir: &Scratch, args: &[&str], vars: &[(&str, &str)]) -> Output {
    let mut command = mek(dir, args, vars);
    tokio::task::spawn_blocking(move || command.stdin(Stdio::null()).output()).await.expect("join").expect("run mek")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("UTF-8")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_asks_in_a_checkout() {
    let server = FakeServer::start(github).await;
    let dir = checkout(&server.address);

    let list = run(&dir, &["run", "list"], &[]).await;
    assert_eq!(list.status.code(), Some(0), "{}", text(&list.stderr));
    assert_eq!(
        text(&list.stdout),
        "STATE   RUN  WORKFLOW  BRANCH  AGE  TITLE\nfailed  7    CI        main    -    Fix it\npassed  8    CI        main    -    Fix it\n"
    );

    let wait = run(&dir, &["run", "wait", "7"], &[]).await;
    assert_eq!(wait.status.code(), Some(1), "red");
    assert!(text(&wait.stdout).ends_with(
        "First error, in check, step Tests:\n  error: it broke\n  Process completed with exit code 1.\nThe whole log: mek run log 9\n"
    ));
    assert_eq!(run(&dir, &["run", "view", "7"], &[]).await.status.code(), Some(0), "showing it worked");
    assert_eq!(run(&dir, &["run", "wait", "8"], &[]).await.status.code(), Some(0), "green");

    let json = run(&dir, &["run", "view", "7", "--json", "state,firstError"], &[]).await;
    let json: Value = serde_json::from_slice(&json.stdout).expect("JSON");
    assert_eq!(json["state"], "failed");
    assert_eq!(json["firstError"]["log"], "error: it broke\nProcess completed with exit code 1.");
    assert_eq!(json.as_object().map(serde_json::Map::len), Some(2));

    let log = run(&dir, &["run", "log", "9", "--tail", "2"], &[]).await;
    assert_eq!(text(&log.stdout), "error: it broke\n##[error]Process completed with exit code 1.\n");
}

/// `mek run wait 7 | true` still says that the run is red.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reader_that_has_gone_doesnt_make_a_red_run_green() {
    let server = FakeServer::start(github).await;
    let dir = checkout(&server.address);
    for (id, code) in [("7", 1), ("8", 0)] {
        let (reader, writer) = std::io::pipe().expect("a pipe");
        drop(reader);
        let mut command = mek(&dir, &["run", "wait", id], &[]);
        let out = tokio::task::spawn_blocking(move || command.stdin(Stdio::null()).stdout(writer).stderr(Stdio::piped()).output());
        let out = out.await.expect("join").expect("run mek");
        assert_eq!((out.status.code(), text(&out.stderr).as_str()), (Some(code), ""), "{id}");
    }
}

/// The checkout chooses the host, so a token in a variable isn't for it unless `GH_HOST` says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_token_is_the_one_for_the_host() {
    let server = FakeServer::start(github).await;
    let dir = checkout(&server.address);
    let variable = ("GH_ENTERPRISE_TOKEN", "from-a-variable");
    for vars in [&[][..], &[variable], &[("GH_TOKEN", "for-github.com")], &[variable, ("GH_HOST", &server.address)]] {
        let out = run(&dir, &["run", "view", "8"], vars).await;
        assert_eq!(out.status.code(), Some(0), "{vars:?}: {}", text(&out.stderr));
    }
    let sent: Vec<_> = server.requests().iter().filter_map(|r| r.header("authorization").map(str::to_owned)).collect();
    // Each view asks twice: for the run and for its jobs.
    let stored = format!("Bearer {STORED}");
    assert_eq!(sent[..6], [stored.as_str(); 6]);
    assert_eq!(sent[6..], ["Bearer from-a-variable"; 2]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_failure_has_its_exit_code_and_shows_no_token() {
    let server = FakeServer::start(github).await;
    let dir = checkout(&server.address);
    for (args, code, says) in [
        (&["run", "view"][..], 2, "required"),
        (&["run", "list", "--commit", "abc"], 2, "not a full commit id"),
        (&["run", "view", "1", "--host", "other.example"], 4, "mek: not signed in to other.example"),
        (&["run", "view", "1", "--host", "foo.github.com"], 2, "mek: --host isn't a host name"),
        (&["run", "view", "404"], 5, "mek: reading the run: not found on 127.0.0.1"),
        (&["run", "rerun", "7", "--attempt", "1", "--failed"], 4, "doesn't let this token do that: it needs a run of the last 30 days"),
        (&["run", "cancel", "7"], 2, "mek: parameter `attempt`: missing. Look at the run first"),
        (&["run", "cancel", "7", "--attempt", "1"], 9, "mek: only a run that isn't finished can be cancelled; this one: failed"),
        (&["run", "list", "--host", "mek"], 7, "mek: mek can't list runs: it has no API for this yet"),
    ] {
        // As much log as there is: it must not show a token either.
        let out = run(&dir, args, &[("RUST_LOG", "trace"), ("GH_TOKEN", "for-github.com")]).await;
        let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
        assert_eq!(out.status.code(), Some(code), "{args:?}: {stderr}");
        assert!(stdout.is_empty() && stderr.contains(says), "{args:?}: {stderr}");
        assert!(!stderr.contains(STORED) && !stderr.contains("for-github.com"), "{args:?}: {stderr}");
    }
}

/// Each session of an agent starts a server of its own, and some use the shell. They count together, also
/// with one that starts when the others have ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn all_servers_and_shells_of_a_user_share_the_limits() {
    // Every run has failed and can start again.
    let again = Mutex::new(BTreeSet::new());
    let server = FakeServer::start(move |request, own| {
        let Some(path) = request.path.strip_prefix("/api/v3/repos/o/r/actions/runs/") else { return Reply::status(404) };
        let mut again = again.lock().expect("lock");
        if let Some(id) = path.strip_suffix("/rerun") {
            again.insert(id.to_owned());
            return Reply::status(201);
        }
        Reply::json(&json!({
            "id": path.parse::<u64>().expect("a run"), "name": "CI", "display_title": "Fix it", "event": "push", "status": "completed",
            "conclusion": "failure", "head_branch": "main", "head_sha": "a".repeat(40), "run_attempt": 1 + u64::from(again.contains(path)),
            "html_url": format!("https://{own}/o/r/actions/runs/{path}"),
        }))
    })
    .await;
    let dir = checkout(&server.address);
    let state = [("LOCALAPPDATA", dir.to_str().expect("UTF-8"))];
    let shell = async |id: &str| run(&dir, &["run", "rerun", id, "--attempt", "1"], &state).await;
    for id in ["1", "2"] {
        assert_eq!(shell(id).await.status.code(), Some(0));
    }
    let session = |runs: std::ops::Range<u64>| {
        let mut command = mek(&dir, &["mcp"], &state);
        tokio::task::spawn_blocking(move || {
            let mut child = mek_testkit::spawn_group(command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()))
                .expect("spawn mek mcp");
            let mut input = child.child().stdin.take().expect("stdin");
            let output = std::io::BufReader::new(child.child().stdout.take().expect("stdout"));
            for id in runs.clone() {
                let call = json!({"name": "run_rerun", "arguments": {"run": id, "attempt": 1}});
                writeln!(input, "{}", json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": call})).expect("write");
            }
            let answers = output.lines().take(runs.count());
            answers.map(|line| line.expect("a line")).filter(|line| line.contains("too_often: ")).count()
        })
    };
    let (one, two) = tokio::join!(session(11..17), session(21..27));
    assert_eq!(one.expect("join") + two.expect("join"), 4, "2 and 12 reruns asked for in one repository, 10 allowed");
    assert_eq!(session(31..34).await.expect("join"), 3, "a new server");
    let refused = shell("41").await;
    assert_eq!(refused.status.code(), Some(6));
    assert!(text(&refused.stderr).contains("the runs of one repository at most 10 times in 60m"), "{}", text(&refused.stderr));
    let sent = server.requests().iter().filter(|request| request.method == "POST").count();
    assert_eq!(sent, 10);
}

/// `mek mcp`, as a client starts it: one line in, one line out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_asks_over_stdio() {
    let server = FakeServer::start(github).await;
    let dir = checkout(&server.address);
    let mut command = mek(&dir, &["mcp"], &[]);
    let replies = tokio::task::spawn_blocking(move || {
        let mut child =
            mek_testkit::spawn_group(command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())).expect("spawn mek mcp");
        let mut input = child.child().stdin.take().expect("stdin");
        let mut output = std::io::BufReader::new(child.child().stdout.take().expect("stdout"));
        let mut ask = |message: Value| -> Value {
            writeln!(input, "{message}").expect("write");
            let mut line = String::new();
            output.read_line(&mut line).expect("read");
            serde_json::from_str(&line).expect("a line of JSON")
        };
        let replies = [
            ask(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}})),
            ask(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})),
            ask(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "run_view", "arguments": {"run": 7}}})),
        ];
        drop(input);
        assert!(child.child().wait().expect("wait").success(), "it ends with its input");
        replies
    })
    .await
    .expect("join");
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "mek");
    let names: Vec<_> = replies[1]["result"]["tools"].as_array().expect("tools").iter().map(|t| t["name"].clone()).collect();
    assert_eq!(names, ["run_list", "run_view", "run_why", "run_wait", "run_log", "run_rerun", "run_cancel", "pr_checks"]);
    let answer: Value = serde_json::from_str(replies[2]["result"]["content"][0]["text"].as_str().expect("text")).expect("JSON");
    assert_eq!((&answer["title"], &answer["firstError"]["step"]), (&json!("Fix it"), &json!("Tests")));
    assert!(answer["_untrusted"].is_string());
}

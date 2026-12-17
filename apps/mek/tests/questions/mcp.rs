//! `mek mcp` as a client starts it: the built program, one message a line, feature by feature.
//! `docs/cli.md`, "MCP version 2", has the table of these.

use super::{Reply, Request, checkout, github, mek};
use mek_cli::fake::FakeServer;
use mek_testkit::Scratch;
use serde_json::{Value, json};
use std::io::{BufRead as _, BufReader, Write as _};
use std::process::{ChildStdin, ChildStdout, Stdio};

const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const ABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const SERVER: &str = "io.modelcontextprotocol/serverInfo";
const SUBSCRIPTION: &str = "io.modelcontextprotocol/subscriptionId";
const SPOKEN: [&str; 4] = ["2024-11-05", "2025-06-18", "2025-11-25", "2026-07-28"];

/// A client of `mek mcp`. The group it runs in is killed if the test fails.
pub(super) struct Client {
    child: mek_testkit::GroupChild,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Client {
    pub(super) fn start(dir: &Scratch) -> Client {
        let mut command = mek(dir, &["mcp"], &[("LOCALAPPDATA", dir.to_str().expect("UTF-8"))]);
        let mut child =
            mek_testkit::spawn_group(command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())).expect("spawn mek mcp");
        let input = child.child().stdin.take().expect("stdin");
        let output = BufReader::new(child.child().stdout.take().expect("stdout"));
        Client { child, input, output }
    }

    pub(super) fn send(&mut self, line: &str) {
        writeln!(self.input, "{line}").expect("write");
    }

    pub(super) fn next(&mut self) -> Value {
        let mut line = String::new();
        self.output.read_line(&mut line).expect("read");
        serde_json::from_str(&line).expect("a line of JSON")
    }

    /// Sends a request as revision 2026-07-28 has it and gives the next message.
    fn ask(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(&request(id, method, params).to_string());
        self.next()
    }

    /// Closes the input; the server has to end well. Gives what it still said.
    fn end(mut self) -> Vec<Value> {
        drop(self.input);
        let rest = self.output.lines().map(|line| serde_json::from_str(&line.expect("read")).expect("a line of JSON")).collect();
        assert!(self.child.child().wait().expect("wait").success(), "it ends with its input");
        rest
    }
}

pub(super) fn request(id: u64, method: &str, mut params: Value) -> Value {
    params["_meta"] = json!({VERSION: "2026-07-28", ABILITIES: {}});
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

/// Runs `talk` with a server beside a fake GitHub.
async fn with(answer: impl Fn(&Request, &str) -> Reply + Send + Sync + 'static, talk: impl FnOnce(Client) + Send + 'static) {
    let server = FakeServer::start(answer).await;
    let dir = checkout(&server.address);
    let client = Client::start(&dir);
    tokio::task::spawn_blocking(move || talk(client)).await.expect("join");
}

/// Run 1 never ends.
fn endless(request: &Request, own: &str) -> Reply {
    if request.path.ends_with("/actions/runs/1") {
        return Reply::json(&json!({
            "id": 1, "name": "CI", "display_title": "Fix it", "event": "push", "status": "in_progress",
            "head_branch": "main", "head_sha": "a".repeat(40), "html_url": format!("https://{own}/o/r/actions/runs/1"),
        }));
    }
    github(request, own)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn discover_says_who_answers_and_what_it_speaks() {
    with(github, |mut client| {
        let found = client.ask(1, "server/discover", json!({}));
        let found = &found["result"];
        assert_eq!(found["resultType"], "complete");
        assert_eq!(found["supportedVersions"], json!(SPOKEN));
        assert_eq!(found["capabilities"], json!({"tools": {}}));
        assert_eq!(found["_meta"][SERVER]["name"], "mek");
        assert_eq!((&found["ttlMs"], &found["cacheScope"]), (&json!(3_600_000), &json!("public")));
        assert!(found["instructions"].as_str().expect("text").contains("run_why"));
        assert_eq!(client.end(), [Value::Null; 0]);
    })
    .await;
}

/// Nothing has to come before a question: no handshake, no discovery.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_answers_without_a_handshake() {
    with(github, |mut client| {
        let view = client.ask(1, "tools/call", json!({"name": "run_view", "arguments": {"run": 7}}));
        let result = &view["result"];
        assert_eq!((&result["resultType"], &result["isError"]), (&json!("complete"), &json!(false)));
        assert_eq!(result["_meta"][SERVER]["name"], "mek");
        let text = result["content"][0]["text"].as_str().expect("text");
        assert!(text.starts_with("{\"_untrusted\":"), "{text}");
        let answer: Value = serde_json::from_str(text).expect("JSON");
        assert_eq!((&answer["title"], &answer["firstError"]["step"]), (&json!("Fix it"), &json!("Tests")));
        client.end();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_tools_come_in_a_fixed_order_with_schemas_and_hints() {
    with(github, |mut client| {
        let first = client.ask(1, "tools/list", json!({}));
        let list = &first["result"];
        assert_eq!((&list["resultType"], &list["ttlMs"], &list["cacheScope"]), (&json!("complete"), &json!(3_600_000), &json!("public")));
        assert_eq!(list["_meta"][SERVER]["name"], "mek");
        let tools = list["tools"].as_array().expect("tools");
        let names: Vec<_> = tools.iter().map(|tool| tool["name"].as_str().expect("a name")).collect();
        // CI's tools first, then those of mek's own surfaces (crates/mek-ux), each once.
        let ci = ["run_list", "run_view", "run_why", "run_wait", "run_log", "run_rerun", "run_cancel", "pr_checks"];
        assert_eq!(names[..ci.len()], ci);
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "a tool is listed twice");
        assert!(names.contains(&"settings_set"));
        for tool in &tools[..ci.len()] {
            let changes = ["run_rerun", "run_cancel"].contains(&tool["name"].as_str().expect("a name"));
            assert_eq!(tool["inputSchema"]["type"], "object");
            assert_eq!(
                (&tool["annotations"]["readOnlyHint"], &tool["annotations"]["destructiveHint"]),
                (&json!(!changes), &json!(changes))
            );
        }
        assert_eq!(client.ask(2, "tools/list", json!({}))["result"], first["result"]);
        client.end();
    })
    .await;
}

/// Each request says what its client speaks. One that doesn't, or speaks something else, gets an error.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn version_and_abilities_are_checked_in_each_request() {
    with(github, |mut client| {
        let mut send = |meta: Value| {
            client.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {"_meta": meta}}).to_string());
            client.next()
        };
        let unknown = &send(json!({VERSION: "1900-01-01", ABILITIES: {}}))["error"];
        assert_eq!((&unknown["code"], &unknown["data"]), (&json!(-32022), &json!({"requested": "1900-01-01", "supported": SPOKEN})));
        for (meta, missing) in [(json!({VERSION: "2026-07-28"}), ABILITIES), (json!({ABILITIES: {}}), VERSION)] {
            let error = &send(meta)["error"];
            assert_eq!(error["code"], -32602);
            assert!(error["message"].as_str().expect("text").contains(missing), "{error}");
        }
        assert!(send(json!({VERSION: "2026-07-28", ABILITIES: {}}))["result"].is_object(), "it goes on");
        client.end();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mistakes_have_their_codes() {
    with(github, |mut client| {
        let mut code = |method: &str, params: Value| client.ask(1, method, params)["error"]["code"].clone();
        assert_eq!(code("tools/call", json!({"name": "nope"})), -32602);
        assert_eq!(code("tools/call", json!({"arguments": {}})), -32602, "parameters of another shape");
        // This revision has no ping, and mek has nothing for the others.
        for method in ["ping", "logging/setLevel", "resources/list", "prompts/list", "completion/complete", "tasks/get", "nope"] {
            assert_eq!(code(method, json!({})), -32601, "{method}");
        }
        // What the model asked for wrongly is an answer, so that it can ask again.
        let wrong = client.ask(1, "tools/call", json!({"name": "run_view", "arguments": {"run": "x"}}));
        assert_eq!(wrong["result"]["isError"], true);
        client.end();
    })
    .await;
}

/// The list of tools never changes, so a subscription promises nothing. It is still acknowledged, stays
/// open beside other questions, and ends when the client cancels it or leaves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subscription_is_acknowledged_and_ends_with_a_result() {
    with(github, |mut client| {
        for id in [5, 6] {
            let opened = client.ask(id, "subscriptions/listen", json!({"notifications": {"toolsListChanged": true}}));
            assert_eq!(opened["method"], "notifications/subscriptions/acknowledged");
            assert_eq!(opened["params"], json!({"_meta": {SUBSCRIPTION: id}, "notifications": {}}));
        }
        client.send(&json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 5}}).to_string());
        assert_eq!(client.ask(7, "tools/list", json!({}))["id"], 7, "nothing more about 5");
        let rest = client.end();
        assert_eq!(rest.len(), 1, "{rest:?}");
        assert_eq!((&rest[0]["id"], &rest[0]["result"]["resultType"]), (&json!(6), &json!("complete")));
        assert_eq!(rest[0]["result"]["_meta"][SUBSCRIPTION], 6);
    })
    .await;
}

/// A wait tells how it goes, doesn't keep the next question from an answer, and ends when cancelled.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_tells_its_progress_and_can_be_cancelled() {
    with(endless, |mut client| {
        let mut wait = request(1, "tools/call", json!({"name": "run_wait", "arguments": {"run": 1}}));
        wait["params"]["_meta"]["progressToken"] = json!("mine");
        client.send(&wait.to_string());
        let step = client.next();
        assert_eq!(step["method"], "notifications/progress");
        assert_eq!((&step["params"]["progressToken"], &step["params"]["message"]), (&json!("mine"), &json!("run 1 is running")));
        assert_eq!(client.ask(2, "tools/list", json!({}))["id"], 2);
        client.send(&json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}}).to_string());
        assert_eq!(client.ask(3, "tools/list", json!({}))["id"], 3);
        assert_eq!(client.end(), [Value::Null; 0], "no answer to what was cancelled");
    })
    .await;
}

/// Older clients begin with a handshake, may ping, and get results as their revision has them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn older_clients_begin_with_a_handshake() {
    // Not 2025-03-26, whose batches mek doesn't read: it offers the newest that has a handshake.
    for (asked, agreed) in
        [("2024-11-05", "2024-11-05"), ("2025-06-18", "2025-06-18"), ("2025-11-25", "2025-11-25"), ("2025-03-26", "2025-11-25")]
    {
        with(github, move |mut client| {
            let mut ask = |id: u64, method: &str, params: Value| {
                client.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string());
                client.next()["result"].clone()
            };
            let who = json!({"name": "a client", "version": "1"});
            let hello = ask(1, "initialize", json!({"protocolVersion": asked, "capabilities": {}, "clientInfo": who}));
            assert_eq!((&hello["protocolVersion"], &hello["serverInfo"]["name"]), (&json!(agreed), &json!("mek")));
            assert_eq!(ask(2, "ping", json!({})), json!({}));
            let list = ask(3, "tools/list", json!({}));
            assert_eq!(list.as_object().expect("a list").keys().collect::<Vec<_>>(), ["tools"], "nothing from the newer revision");
            let view = ask(4, "tools/call", json!({"name": "run_view", "arguments": {"run": 7}}));
            assert_eq!(view.as_object().expect("an answer").keys().collect::<Vec<_>>(), ["content", "isError"]);
            client.end();
        })
        .await;
    }
}

/// A message may have 1 MB. What is longer or no message gets an error, and the server goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_is_no_message_gets_an_error() {
    with(github, |mut client| {
        let deep = format!("{}{}", "[".repeat(200), "]".repeat(200));
        let nested = request(2, "tools/list", json!({"deep": serde_json::Value::Null})).to_string().replace("null", &deep);
        // Its id comes last.
        let long = format!(r#"{{"jsonrpc": "2.0", "method": "tools/list", "params": {{"x": "{}"}}, "id": 3}}"#, "x".repeat(2 << 20));
        for (line, code) in [("{not json", -32700), (&*nested, -32700), (&*long, -32700), ("[1]", -32600), (r#"{"id": 4}"#, -32600)] {
            client.send(line);
            assert_eq!(client.next()["error"]["code"], code, "{}", &line[..line.len().min(80)]);
        }
        assert_eq!(client.ask(5, "tools/list", json!({}))["id"], 5);
        client.end();
    })
    .await;
}

/// mek asks nothing, so it has no use for an answer, also when that comes first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_to_nothing_is_ignored() {
    with(github, |mut client| {
        client.send(r#"{"jsonrpc": "2.0", "id": 1, "result": {}}"#);
        client.send(r#"{"jsonrpc": "2.0", "id": 1, "error": {"code": 1, "message": "no"}}"#);
        assert_eq!(client.ask(1, "tools/list", json!({}))["id"], 1);
        client.end();
    })
    .await;
}

/// The list has one page, so there is no cursor that mek could have given.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_cursor_is_an_error() {
    with(github, |mut client| {
        let list = client.ask(1, "tools/list", json!({}));
        assert!(list["result"].get("nextCursor").is_none());
        assert_eq!(client.ask(2, "tools/list", json!({"cursor": "x"}))["error"]["code"], -32602);
        client.end();
    })
    .await;
}

/// The program ends soon after its input, though its last answers fill the pipe and nobody reads them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_ends_though_nobody_reads() {
    with(github, |mut client| {
        for id in 0..60 {
            client.send(&request(id, "tools/list", json!({})).to_string());
        }
        let Client { mut child, input, output } = client;
        drop(input);
        assert_eq!(child.child().wait().expect("wait").code(), Some(3), "answers are missing");
        drop(output);
    })
    .await;
}

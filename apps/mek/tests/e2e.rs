//! End-to-end: real server on an ephemeral port, real client, real TLS. One test binary for the
//! whole suite (each `tests/*.rs` file links its own binary, so they're kept together).
#![expect(clippy::disallowed_methods, reason = "end-to-end tests drive the built binary and the scripts as child processes")]

use mek_client::{ClientOptions, HttpClient};
use mek_core::paginator::Page;
use mek_server::{AppState, Config, ServeOptions, User};
use serde_json::Value;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

struct Server {
    addr: SocketAddr,
    state: AppState,
    stop: Option<oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl Server {
    async fn start(tls: Option<Arc<mek_tls::rustls::ServerConfig>>) -> Server {
        let state = AppState::new(Config::default());
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (stop, rx) = oneshot::channel::<()>();
        let app = mek_server::router(state.clone());
        let opts = ServeOptions { tls, shutdown_timeout: Duration::from_secs(2), ..Default::default() };
        let task = tokio::spawn(mek_server::serve(listener, app, opts, async {
            let _ = rx.await;
        }));
        Server { addr, state, stop: Some(stop), task }
    }

    fn url(&self, scheme: &str, path: &str) -> String {
        format!("{scheme}://{}{path}", self.addr)
    }

    async fn shutdown(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let r = tokio::time::timeout(Duration::from_secs(5), self.task).await;
        assert!(matches!(r, Ok(Ok(Ok(())))), "server shut down cleanly: {r:?}");
    }
}

fn client(opts: ClientOptions) -> HttpClient {
    HttpClient::new(opts).expect("client")
}

fn tls_pair() -> (Arc<mek_tls::rustls::ServerConfig>, mek_tls::ClientOptions) {
    let ss = mek_tls::self_signed(&["localhost".into(), "127.0.0.1".into()]).expect("cert");
    let server = mek_tls::server_config(ss.identity.clone(), &[mek_tls::ALPN_H2, mek_tls::ALPN_HTTP11]).expect("server cfg");
    let client = mek_tls::ClientOptions { trust: mek_tls::Trust::Custom(ss.identity.certs), ..Default::default() };
    (server, client)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn plaintext_api_h1_and_h2c() {
    let srv = Server::start(None).await;
    let h1 = client(ClientOptions::default());

    let health = h1.get(&srv.url("http", "/healthz")).await.expect("healthz");
    assert_eq!(health.status, 200);
    assert_eq!(health.headers.get("cache-control").map(http::HeaderValue::as_bytes), Some(&b"no-store"[..]));
    assert!(health.headers.contains_key("x-request-id"));
    assert_eq!(health.headers.get("x-content-type-options").map(http::HeaderValue::as_bytes), Some(&b"nosniff"[..]));

    let info: Value = h1.get_json(&srv.url("http", "/api/info")).await.expect("info");
    assert_eq!(info["httpVersion"], "HTTP/1.1");
    assert!(info["peer"].as_str().is_some_and(|p| p.starts_with("127.0.0.1:")));

    let h2c = client(ClientOptions { h2c: true, ..Default::default() });
    let info: Value = h2c.get_json(&srv.url("http", "/api/info")).await.expect("h2c info");
    assert_eq!(info["httpVersion"], "HTTP/2.0");

    // Pagination + caching + invalidation.
    let first = h1.get(&srv.url("http", "/api/users?pageSize=2")).await.expect("users");
    assert_eq!(first.headers.get("x-cache").map(http::HeaderValue::as_bytes), Some(&b"miss"[..]));
    let page: Page<User> = first.json().expect("page");
    assert_eq!(page.items.iter().map(|u| u.id).collect::<Vec<_>>(), vec![1, 2]);
    assert!(page.has_more);
    let again = h1.get(&srv.url("http", "/api/users?pageSize=2")).await.expect("users");
    assert_eq!(again.headers.get("x-cache").map(http::HeaderValue::as_bytes), Some(&b"hit"[..]));
    let cursor = page.next_cursor.expect("cursor");
    let next: Page<User> = h1.get_json(&srv.url("http", &format!("/api/users?pageSize=10&cursor={cursor}"))).await.expect("next");
    assert_eq!(next.items.first().map(|u| u.id), Some(3));
    assert!(!next.has_more);

    let created: User = h1.post_json(&srv.url("http", "/api/users"), &serde_json::json!({"name": "Margaret"})).await.expect("create");
    assert_eq!(created.id, 6);
    let after = h1.get(&srv.url("http", "/api/users?pageSize=2")).await.expect("users");
    assert_eq!(after.headers.get("x-cache").map(http::HeaderValue::as_bytes), Some(&b"miss"[..]), "create invalidated the cache");

    let bad = h1.post_json::<_, Value>(&srv.url("http", "/api/users"), &serde_json::json!({"name": " "})).await;
    assert!(matches!(bad, Err(mek_client::Error::Status { status: 400, .. })));
    let bad_cursor = h1.get(&srv.url("http", "/api/users?cursor=@@")).await.expect("resp");
    assert_eq!(bad_cursor.status, 400);

    let missing = h1.get(&srv.url("http", "/nope")).await.expect("404");
    assert_eq!(missing.status, 404);
    let body: Value = missing.json().expect("json");
    assert_eq!(body["error"]["code"], "not_found");

    // Traffic is keyed by matched route.
    let traffic: Vec<Value> = h1.get_json(&srv.url("http", "/api/admin/traffic")).await.expect("traffic");
    let users_get = traffic.iter().find(|t| t["path"] == "/api/users" && t["method"] == "GET").expect("users route");
    assert_eq!(users_get["count"], 5);
    assert_eq!(users_get["status4xx"], 1);

    let probes: Vec<Value> = h1.get_json(&srv.url("http", "/api/admin/healthchecks")).await.expect("probes");
    assert!(probes.iter().all(|p| p["healthy"] == true), "{probes:?}");

    // Prometheus exposition reflects the same requests, by matched route.
    let _ = mek_client::ws::connect(&srv.url("ws", "/ws"), mek_tls::ClientOptions::default()).await.expect("ws");
    let metrics = h1.get(&srv.url("http", "/metrics")).await.expect("metrics");
    assert_eq!(metrics.status, 200);
    assert!(metrics.headers.get("content-type").is_some_and(|v| v.as_bytes().starts_with(b"application/openmetrics-text")));
    let text = metrics.text();
    assert!(text.contains(r#"mek_http_requests_total{method="GET",route="/api/users",status="200"} 4"#), "{text}");
    assert!(text.contains(r#"mek_http_requests_total{method="GET",route="/api/users",status="400"} 1"#), "{text}");
    assert!(text.contains("mek_http_request_duration_seconds_bucket"), "{text}");
    assert!(text.contains("mek_build_info"), "{text}");

    // Readiness drains before shutdown.
    assert_eq!(h1.get(&srv.url("http", "/readyz")).await.expect("ready").status, 200);
    srv.state.set_shutting_down();
    assert_eq!(h1.get(&srv.url("http", "/readyz")).await.expect("ready").status, 503);
    srv.shutdown().await;
}

/// Every entry in the capability table is listed by `GET /api/methods` and callable at
/// `POST /api/call/{name}`, with no per-method route code.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn capability_table_is_listed_and_callable_over_http() {
    let srv = Server::start(None).await;
    let h1 = client(ClientOptions::default());

    let listed: Vec<Value> = h1.get_json(&srv.url("http", "/api/methods")).await.expect("methods");
    let names: Vec<&str> = listed.iter().filter_map(|m| m["name"].as_str()).collect();
    let table: Vec<&str> = mek_server::methods::METHODS.iter().map(|m| m.name).collect();
    assert_eq!(names, table);
    assert!(listed.iter().all(|m| m["safety"].is_string() && m["inputSchema"]["type"] == "object"), "{listed:?}");

    for m in mek_server::methods::METHODS {
        let params: serde_json::Map<String, Value> = m
            .params
            .iter()
            .filter(|p| p.required)
            .map(|p| (p.name.to_string(), serde_json::from_str(p.example).expect("example")))
            .collect();
        let resp = h1.post_json::<_, Value>(&srv.url("http", &format!("/api/call/{}", m.name)), &params).await;
        match resp {
            Ok(_) => {}
            Err(mek_client::Error::Status { status, body }) => {
                assert_ne!(status, 404, "{} not routed: {body}", m.name);
                assert!(!body.contains("missing_param"), "{}: {body}", m.name);
            }
            Err(e) => panic!("{}: {e}", m.name),
        }
    }

    let created: Value =
        h1.post_json(&srv.url("http", "/api/call/users.create"), &serde_json::json!({"name": "Hedy"})).await.expect("call");
    let user: User = h1
        .get_json(&srv.url("http", "/api/users?pageSize=100"))
        .await
        .map(|p: Page<User>| p.items.into_iter().find(|u| u.name == "Hedy").expect("created through the table, listed by the route"))
        .expect("users");
    assert_eq!(Value::from(user.id), created["id"]);

    let empty = h1.send(http::Method::POST, &srv.url("http", "/api/call/admin.traffic"), &[], None).await.expect("empty body");
    assert_eq!(empty.status, 200);
    // A cross-site page can send `text/plain` without a preflight; it must not reach a write.
    let text = [(http::header::CONTENT_TYPE, http::HeaderValue::from_static("text/plain"))];
    let csrf = h1
        .send(http::Method::POST, &srv.url("http", "/api/call/users.create"), &text, Some(r#"{"name":"Eve"}"#.into()))
        .await
        .expect("text/plain body");
    assert_eq!(csrf.status, 415);
    let bare = h1.send(http::Method::POST, &srv.url("http", "/api/call/users.create"), &[], None).await.expect("bare write");
    assert_eq!(bare.status, 415);
    let unknown = h1.post_json::<_, Value>(&srv.url("http", "/api/call/nope"), &serde_json::json!({})).await;
    assert!(matches!(unknown, Err(mek_client::Error::Status { status: 404, .. })), "{unknown:?}");
    srv.shutdown().await;
}

/// `mek mcp` over real stdio: every table entry is a tool, a call goes through the table, and
/// every stdout line is a JSON-RPC message (logs, even at `debug`, stay on stderr).
#[test]
fn mcp_serves_the_capability_table_over_stdio() {
    use std::io::Write as _;
    let mut child = mek_testkit::spawn_group(
        std::process::Command::new(env!("CARGO_BIN_EXE_mek"))
            .args(["mcp", "--log", "debug"])
            .env_remove("DATABASE_URL")
            .env_remove("VALKEY_URL")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped()),
    )
    .expect("spawn mek mcp");
    let input = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"e2e","version":"0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"users.create","arguments":{"name":"Hedy"}}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"users.list","arguments":{"pageSize":100}}}"#,
    ];
    child.child().stdin.take().expect("stdin").write_all(format!("{}\n", input.join("\n")).as_bytes()).expect("write");
    let out = child.wait_with_output().expect("mek mcp exits at EOF");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

    let replies: Vec<Value> = String::from_utf8(out.stdout)
        .expect("utf-8")
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("stdout line isn't JSON ({e}): {l}")))
        .collect();
    assert!(replies.iter().all(|r| r["jsonrpc"] == "2.0"), "{replies:?}");
    let ids: Vec<&Value> = replies.iter().map(|r| &r["id"]).collect();
    assert_eq!(ids, [1, 2, 3, 4], "the notification gets no reply");

    let tools: Vec<&str> = replies[1]["result"]["tools"].as_array().expect("tools").iter().filter_map(|t| t["name"].as_str()).collect();
    let table: Vec<&str> = mek_server::methods::METHODS.iter().map(|m| m.name).collect();
    assert_eq!(tools, table);
    assert_eq!(replies[2]["result"]["structuredContent"]["name"], "Hedy", "{}", replies[2]);
    let listed = replies[3]["result"]["content"][0]["text"].as_str().expect("text");
    assert!(listed.contains("\"Hedy\""), "the create and the list share the session's state: {listed}");
}

// The table walk: every method `GET /api/methods` lists is called once through each front (HTTP
// `/api/call`, `mek mcp`, in-process `mek call`) and judged against a committed baseline, so a new
// method with no way to call it shows up as a gap instead of going untested. Arguments come from
// `tests/table-walk/fixtures.json`, which lists exceptions only; known failures and skips live in
// `tests/table-walk/baseline.json`. Each run writes report.json and report.md under
// `target/tmp/table-walk/<commit>/`.

const FRONTS: [&str; 3] = ["http", "mcp", "cli"];

#[derive(Clone, Debug, PartialEq)]
enum Outcome {
    Pass,
    Fail(String),
    Skip(String),
}

impl Outcome {
    fn label(&self) -> (&'static str, &str) {
        match self {
            Outcome::Pass => ("pass", ""),
            Outcome::Fail(d) => ("fail", d),
            Outcome::Skip(d) => ("skip", d),
        }
    }
}

/// How to call one method: its params and, when it should fail, the error code it must return.
#[derive(Clone, Debug, PartialEq)]
struct Call {
    params: Value,
    expect: Option<String>,
}

/// The call for each listed method: its fixture, `{}` when it has no required params, or a
/// "no fixture" gap naming what it requires.
fn walk_plan(listed: &[Value], fixtures: &Value) -> Vec<(String, Result<Call, String>)> {
    listed
        .iter()
        .filter_map(|m| m["name"].as_str().map(|name| (name, m)))
        .map(|(name, m)| {
            let plan = if let Some(f) = fixtures["methods"].get(name) {
                Ok(Call {
                    params: f.get("params").cloned().unwrap_or_else(|| serde_json::json!({})),
                    expect: f["expect"].as_str().map(str::to_owned),
                })
            } else {
                let required: Vec<&str> = m["inputSchema"]["required"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                if required.is_empty() {
                    Ok(Call { params: serde_json::json!({}), expect: None })
                } else {
                    Err(format!("no fixture; requires {}", required.join(", ")))
                }
            };
            (name.to_owned(), plan)
        })
        .collect()
}

/// A front's answer (the result, or an error code and message) judged against the call.
fn judge(answer: Result<Value, (String, String)>, expect: Option<&str>) -> Outcome {
    match (answer, expect) {
        (Ok(_), None) => Outcome::Pass,
        (Ok(_), Some(code)) => Outcome::Fail(format!("expected error `{code}`, got a result")),
        (Err((code, _)), Some(want)) if code == want => Outcome::Pass,
        (Err((code, message)), _) => Outcome::Fail(format!("{code}: {message}")),
    }
}

/// Outcomes that aren't passes and aren't in the baseline, then baseline keys that now pass or
/// were never walked.
fn against_baseline(outcomes: &[(String, Outcome)], known: &serde_json::Map<String, Value>) -> (Vec<String>, Vec<String>) {
    let regressions = outcomes
        .iter()
        .filter(|(key, o)| *o != Outcome::Pass && !known.contains_key(key))
        .map(|(key, o)| format!("{key}: {} {}", o.label().0, o.label().1))
        .collect();
    let mut stale: Vec<String> =
        known.keys().filter(|k| outcomes.iter().find(|(key, _)| key == *k).is_none_or(|(_, o)| *o == Outcome::Pass)).cloned().collect();
    stale.sort();
    (regressions, stale)
}

fn walk_key(method: &str, front: &str) -> String {
    format!("{method} via {front}")
}

/// An `ApiError` envelope's code and message.
fn envelope(body: &str) -> (String, String) {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    match v["error"]["code"].as_str() {
        Some(code) => (code.to_owned(), v["error"]["message"].as_str().unwrap_or_default().to_owned()),
        None => ("unparsed".to_owned(), body.to_owned()),
    }
}

/// "code: message", as the MCP and CLI fronts print an `ApiError`.
fn code_message(text: &str) -> (String, String) {
    match text.split_once(": ") {
        Some((code, message)) => (code.to_owned(), message.to_owned()),
        None => ("unparsed".to_owned(), text.to_owned()),
    }
}

async fn walk_http(srv: &Server, calls: &[(String, Call)]) -> Vec<Result<Value, (String, String)>> {
    let h1 = client(ClientOptions::default());
    let mut out = Vec::new();
    for (name, call) in calls {
        out.push(match h1.post_json::<_, Value>(&srv.url("http", &format!("/api/call/{name}")), &call.params).await {
            Ok(v) => Ok(v),
            Err(mek_client::Error::Status { body, .. }) => Err(envelope(&body)),
            Err(e) => Err(("transport".to_owned(), e.to_string())),
        });
    }
    out
}

/// One `mek mcp` session: `tools/list` must match `listed`, then one `tools/call` per call.
fn walk_mcp(listed: &[&str], calls: &[(String, Call)]) -> Vec<Result<Value, (String, String)>> {
    use std::io::Write as _;
    let mut lines = vec![
        serde_json::json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "table-walk", "version": "0"}}}),
        serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
    ];
    for (i, (name, call)) in calls.iter().enumerate() {
        lines.push(
            serde_json::json!({"jsonrpc": "2.0", "id": i + 2, "method": "tools/call", "params": {"name": name, "arguments": call.params}}),
        );
    }
    let input: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let mut child = mek_testkit::spawn_group(
        std::process::Command::new(env!("CARGO_BIN_EXE_mek"))
            .arg("mcp")
            .env_remove("DATABASE_URL")
            .env_remove("VALKEY_URL")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped()),
    )
    .expect("spawn mek mcp");
    child.child().stdin.take().expect("stdin").write_all(input.as_bytes()).expect("write");
    let out = child.wait_with_output().expect("mek mcp exits at EOF");
    assert!(out.status.success(), "rb mcp: {}", String::from_utf8_lossy(&out.stderr));
    let replies: Vec<Value> = String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let reply = |id: usize| replies.iter().find(|r| r["id"] == id);
    let tools: Vec<&str> =
        reply(1).and_then(|r| r["result"]["tools"].as_array()).into_iter().flatten().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(tools, listed, "rb mcp's tools/list is the table /api/methods lists");
    (0..calls.len())
        .map(|i| match reply(i + 2) {
            None => Err(("no_reply".to_owned(), "rb mcp sent no reply".to_owned())),
            Some(r) if r.get("error").is_some() => Err(("rpc".to_owned(), r["error"]["message"].to_string())),
            Some(r) => {
                let text = r["result"]["content"][0]["text"].as_str().unwrap_or_default();
                if r["result"]["isError"] == true {
                    Err(code_message(text))
                } else {
                    serde_json::from_str(text).map_err(|e| ("unparsed".to_owned(), e.to_string()))
                }
            }
        })
        .collect()
}

/// In-process `mek call <name> --json <params>`, one process per call.
fn walk_cli(calls: &[(String, Call)]) -> Vec<Result<Value, (String, String)>> {
    calls
        .iter()
        .map(|(name, call)| {
            let out = std::process::Command::new(env!("CARGO_BIN_EXE_mek"))
                .args(["call", name, "--json", &call.params.to_string()])
                .env_remove("DATABASE_URL")
                .env_remove("VALKEY_URL")
                .env_remove("MEK_URL")
                .output()
                .expect("run mek call");
            if out.status.success() {
                serde_json::from_slice(&out.stdout).map_err(|e| ("unparsed".to_owned(), e.to_string()))
            } else {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let line = stderr.lines().find_map(|l| l.strip_prefix("Error: ")).unwrap_or(stderr.trim());
                Err(code_message(line))
            }
        })
        .collect()
}

fn write_walk_report(outcomes: &[(String, Outcome)], regressions: &[String], stale: &[String]) -> std::path::PathBuf {
    let rev = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(repo_root())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map_or_else(|| "unknown".to_owned(), |o| String::from_utf8_lossy(&o.stdout).trim().to_owned());
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("table-walk").join(rev);
    std::fs::create_dir_all(&dir).expect("report dir");
    let rows: Vec<Value> =
        outcomes.iter().map(|(key, o)| serde_json::json!({"call": key, "outcome": o.label().0, "detail": o.label().1})).collect();
    let json = serde_json::json!({"outcomes": rows, "regressions": regressions, "staleBaseline": stale});
    std::fs::write(dir.join("report.json"), serde_json::to_string_pretty(&json).expect("json")).expect("report.json");
    let count = |l: &str| outcomes.iter().filter(|(_, o)| o.label().0 == l).count();
    let mut md = format!(
        "# Table walk\n\n{} pass, {} fail, {} skip; {} regressions, {} stale baseline entries.\n\n| Call | Outcome | Detail |\n|---|---|---|\n",
        count("pass"),
        count("fail"),
        count("skip"),
        regressions.len(),
        stale.len()
    );
    for (key, o) in outcomes {
        md.push_str(&format!("| {key} | {} | {} |\n", o.label().0, o.label().1.replace('|', "\\|")));
    }
    std::fs::write(dir.join("report.md"), md).expect("report.md");
    dir
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn table_walk_calls_every_method_through_every_front() {
    let fixtures: Value = serde_json::from_str(&repo_file("apps/mek/tests/table-walk/fixtures.json")).expect("fixtures.json");
    let baseline: Value = serde_json::from_str(&repo_file("apps/mek/tests/table-walk/baseline.json")).expect("baseline.json");
    let known = baseline["known"].as_object().cloned().unwrap_or_default();

    let srv = Server::start(None).await;
    let listed: Vec<Value> = client(ClientOptions::default()).get_json(&srv.url("http", "/api/methods")).await.expect("methods");
    let names: Vec<&str> = listed.iter().filter_map(|m| m["name"].as_str()).collect();
    if let Some(methods) = fixtures["methods"].as_object() {
        let unknown: Vec<&String> = methods.keys().filter(|k| !names.contains(&k.as_str())).collect();
        assert!(unknown.is_empty(), "fixtures for methods the table doesn't list: {unknown:?}");
    }

    let plan = walk_plan(&listed, &fixtures);
    let calls: Vec<(String, Call)> = plan.iter().filter_map(|(n, p)| p.clone().ok().map(|c| (n.clone(), c))).collect();
    let http = walk_http(&srv, &calls).await;
    srv.shutdown().await;
    let mcp = tokio::task::spawn_blocking({
        let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
        let calls = calls.clone();
        move || walk_mcp(&names.iter().map(String::as_str).collect::<Vec<_>>(), &calls)
    })
    .await
    .expect("mcp walk");
    let cli = tokio::task::spawn_blocking({
        let calls = calls.clone();
        move || walk_cli(&calls)
    })
    .await
    .expect("cli walk");

    let mut answers = [http, mcp, cli].map(Vec::into_iter);
    let mut outcomes = Vec::new();
    for (name, p) in &plan {
        for (front, answers) in FRONTS.iter().zip(answers.iter_mut()) {
            let outcome = match p {
                Ok(call) => judge(answers.next().expect("one answer per call"), call.expect.as_deref()),
                Err(gap) => Outcome::Skip(gap.clone()),
            };
            outcomes.push((walk_key(name, front), outcome));
        }
    }
    let (regressions, stale) = against_baseline(&outcomes, &known);
    let dir = write_walk_report(&outcomes, &regressions, &stale);
    assert_eq!(outcomes.len(), names.len() * FRONTS.len());
    assert!(
        regressions.is_empty(),
        "table walk regressions (add a fixture, fix the method, or baseline it with a reason; report in {}):\n{}",
        dir.display(),
        regressions.join("\n")
    );
    assert!(stale.is_empty(), "baseline entries that pass or no longer exist; remove them: {stale:?}");
}

/// The walk's own logic, without a server: a new method needing params with no fixture is a gap
/// and so a regression, an expected error is a pass, a baselined failure isn't a regression, and
/// a baseline entry that passes is stale.
#[test]
fn table_walk_reports_gaps_expected_errors_and_stale_baseline_entries() {
    let listed = vec![
        serde_json::json!({"name": "a.list", "inputSchema": {"required": []}}),
        serde_json::json!({"name": "a.new", "inputSchema": {"required": ["id", "kind"]}}),
        serde_json::json!({"name": "a.verify", "inputSchema": {"required": ["token"]}}),
    ];
    let fixtures = serde_json::json!({"methods": {"a.verify": {"params": {"token": "t"}, "expect": "unauthorized"}}});
    let plan = walk_plan(&listed, &fixtures);
    assert_eq!(plan[0], ("a.list".into(), Ok(Call { params: serde_json::json!({}), expect: None })));
    assert_eq!(plan[1], ("a.new".into(), Err("no fixture; requires id, kind".into())));
    assert_eq!(plan[2].1.as_ref().map(|c| c.expect.as_deref()), Ok(Some("unauthorized")));

    let err = |c: &str| Err((c.to_owned(), "m".to_owned()));
    assert_eq!(judge(Ok(Value::Null), None), Outcome::Pass);
    assert_eq!(judge(err("unauthorized"), Some("unauthorized")), Outcome::Pass);
    assert_eq!(judge(Ok(Value::Null), Some("unauthorized")), Outcome::Fail("expected error `unauthorized`, got a result".into()));
    assert_eq!(judge(err("internal"), None), Outcome::Fail("internal: m".into()));

    let outcomes = vec![
        (walk_key("a.list", "http"), Outcome::Pass),
        (walk_key("a.list", "cli"), Outcome::Fail("internal: m".into())),
        (walk_key("a.new", "http"), Outcome::Skip("no fixture; requires id, kind".into())),
        (walk_key("a.verify", "mcp"), Outcome::Pass),
    ];
    let known: serde_json::Map<String, Value> = serde_json::from_value(serde_json::json!({
        "a.list via cli": "known: no store in-process",
        "a.verify via mcp": "fixed since",
        "a.gone via http": "method removed",
    }))
    .expect("known");
    let (regressions, stale) = against_baseline(&outcomes, &known);
    assert_eq!(regressions, ["a.new via http: skip no fixture; requires id, kind"]);
    assert_eq!(stale, ["a.gone via http", "a.verify via mcp"]);
    assert_eq!(envelope(r#"{"error":{"code":"bad_request","message":"x"}}"#), ("bad_request".into(), "x".into()));
    assert_eq!(code_message("missing_param: missing parameter `name`").0, "missing_param");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tls_negotiates_h2_by_alpn_and_falls_back_to_h1() {
    let (server_tls, client_tls) = tls_pair();
    let srv = Server::start(Some(server_tls)).await;
    let url = format!("https://localhost:{}/api/info", srv.addr.port());

    let auto = client(ClientOptions { tls: client_tls.clone(), ..Default::default() });
    let info: Value = auto.get_json(&url).await.expect("h2");
    assert_eq!(info["httpVersion"], "HTTP/2.0");

    let h1 = client(ClientOptions { tls: client_tls.clone(), http1_only: true, ..Default::default() });
    let info: Value = h1.get_json(&url).await.expect("h1");
    assert_eq!(info["httpVersion"], "HTTP/1.1");

    // Untrusted cert is refused; --insecure accepts it.
    let strict = client(ClientOptions::default());
    assert!(strict.get(&url).await.is_err());
    let insecure = client(ClientOptions {
        tls: mek_tls::ClientOptions { trust: mek_tls::Trust::Insecure, ..Default::default() },
        ..Default::default()
    });
    assert_eq!(insecure.get(&url).await.expect("insecure").status, 200);

    // Tokens over TLS.
    let tok: Value = auto
        .post_json(&format!("https://localhost:{}/api/token", srv.addr.port()), &serde_json::json!({"sub": "ada", "ttlSecs": 60}))
        .await
        .expect("token");
    let bearer = format!("Bearer {}", tok["token"].as_str().expect("token str"));
    let me = auto
        .send(
            http::Method::GET,
            &format!("https://localhost:{}/api/me", srv.addr.port()),
            &[(http::header::AUTHORIZATION, http::HeaderValue::from_str(&bearer).expect("hv"))],
            None,
        )
        .await
        .expect("me");
    assert_eq!(me.status, 200);
    assert_eq!(me.json::<Value>().expect("json")["sub"], "ada");
    let anon = auto.get(&format!("https://localhost:{}/api/me", srv.addr.port())).await.expect("anon");
    assert_eq!(anon.status, 401);

    srv.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fallback_router_serves_unmatched_paths_but_api_keeps_json_404s() {
    // What `mek serve --features web` mounts: here a stand-in for the embedded UI.
    let state = AppState::new(Config::default());
    let spa = axum::Router::new().fallback(|| async { ([(http::header::CONTENT_TYPE, "text/html")], "<html>spa</html>") });
    let app = mek_server::router_with_fallback(state, spa);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (stop, rx) = oneshot::channel::<()>();
    let task = tokio::spawn(mek_server::serve(listener, app, ServeOptions::default(), async {
        let _ = rx.await;
    }));
    let c = client(ClientOptions::default());

    for path in ["/", "/users", "/admin/traffic?x=1"] {
        let r = c.get(&format!("http://{addr}{path}")).await.expect("spa");
        assert_eq!((r.status.as_u16(), &r.body[..]), (200, &b"<html>spa</html>"[..]), "{path}");
        // The server's layers wrap the fallback too.
        assert!(r.headers.contains_key("x-request-id"), "{path}");
        assert_eq!(r.headers.get("x-frame-options").map(http::HeaderValue::as_bytes), Some(&b"DENY"[..]));
    }
    for path in ["/api/nope", "/api/users/1/missing"] {
        let r = c.get(&format!("http://{addr}{path}")).await.expect("api 404");
        assert_eq!(r.status, 404, "{path}");
        let v: Value = serde_json::from_slice(&r.body).expect("json envelope");
        assert_eq!(v["error"]["code"], "not_found", "{path}");
    }
    let r = c.get(&format!("http://{addr}/healthz")).await.expect("healthz");
    assert_eq!(r.status, 200);
    let info: Value = c.get_json(&format!("http://{addr}/api/info")).await.expect("info");
    assert_eq!(info["httpVersion"], "HTTP/1.1");

    let _ = stop.send(());
    let _ = task.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn websocket_echo_over_ws_and_wss() {
    let srv = Server::start(None).await;
    let mut ws = mek_client::ws::connect(&srv.url("ws", "/ws"), mek_tls::ClientOptions::default()).await.expect("ws");
    let (reply, _) = mek_client::ws::round_trip(&mut ws, "hello").await.expect("echo");
    assert_eq!(reply, "hello");
    let _ = ws.close(None).await;
    srv.shutdown().await;

    let (server_tls, client_tls) = tls_pair();
    let srv = Server::start(Some(server_tls)).await;
    let mut wss = mek_client::ws::connect(&format!("wss://localhost:{}/ws", srv.addr.port()), client_tls).await.expect("wss");
    for msg in ["one", "two", "three"] {
        assert_eq!(mek_client::ws::round_trip(&mut wss, msg).await.expect("echo").0, msg);
    }
    let _ = wss.close(None).await;
    srv.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn loadgen_against_a_live_server() {
    let srv = Server::start(None).await;
    for (name, opts) in [("h1", ClientOptions::default()), ("h2c", ClientOptions { h2c: true, ..Default::default() })] {
        let target = mek_client::loadgen::HttpTarget { client: client(opts), url: srv.url("http", "/healthz") };
        let run = mek_client::loadgen::start(
            Arc::new(target),
            mek_client::loadgen::Config { concurrency: 8, duration: Duration::from_secs(10), max_requests: Some(400) },
        );
        let snap = tokio::time::timeout(Duration::from_secs(10), run.wait()).await.expect("finishes");
        assert_eq!(snap.total, 400, "{name}");
        assert_eq!(snap.statuses.get(&200), Some(&400), "{name}: {snap:?}");
        assert_eq!(snap.errors, 0, "{name}");
    }
    srv.shutdown().await;
}

/// Runs the `mek` binary off the async runtime so the in-process server keeps serving.
async fn mek_cli(args: Vec<String>) -> std::process::Output {
    tokio::task::spawn_blocking(move || {
        std::process::Command::new(env!("CARGO_BIN_EXE_mek"))
            .args(&args)
            .env_remove("DATABASE_URL")
            .env_remove("VALKEY_URL")
            .env_remove("MEK_URL")
            .output()
            .expect("run mek")
    })
    .await
    .expect("join")
}

fn stdout_ok(out: &std::process::Output, what: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{what}: {:?}\nstdout: {stdout}\nstderr: {}", out.status, String::from_utf8_lossy(&out.stderr));
    stdout
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn admin_commands_against_a_live_server() {
    let srv = Server::start(None).await;
    let h1 = client(ClientOptions::default());
    // 5 seeded + 100 created: `mek admin users` has to follow the cursor past one 100-row page.
    for i in 0..100 {
        let _: User =
            h1.post_json(&srv.url("http", "/api/users"), &serde_json::json!({"name": format!("user-{i}")})).await.expect("create");
    }
    let url = srv.url("http", "");
    let admin = |rest: &[&str]| {
        let mut args: Vec<String> = ["admin", "--url", &url].map(String::from).to_vec();
        args.extend(rest.iter().map(ToString::to_string));
        mek_cli(args)
    };

    let users: Vec<Value> = serde_json::from_str(&stdout_ok(&admin(&["users", "--json"]).await, "users --json")).expect("users json");
    assert_eq!(users.len(), 105);
    assert_eq!(users.last().map(|u| u["name"].clone()), Some(Value::from("user-99")));
    let table = stdout_ok(&admin(&["users"]).await, "users");
    assert!(table.starts_with("      ID  NAME\n"), "{table}");
    assert!(table.ends_with("105 users\n"), "{table}");

    let probes: Vec<Value> = serde_json::from_str(&stdout_ok(&admin(&["health", "--json"]).await, "health --json")).expect("health json");
    assert!(!probes.is_empty() && probes.iter().all(|p| p["healthy"] == true), "{probes:?}");
    let health = stdout_ok(&admin(&["health"]).await, "health");
    assert!(health.lines().all(|l| l.starts_with("ok  ")), "{health}");

    let traffic: Vec<Value> =
        serde_json::from_str(&stdout_ok(&admin(&["traffic", "--json"]).await, "traffic --json")).expect("traffic json");
    let posts = traffic.iter().find(|t| t["path"] == "/api/users" && t["method"] == "POST").expect("POST /api/users row");
    assert_eq!(posts["count"], 100);
    let table = stdout_ok(&admin(&["traffic"]).await, "traffic");
    assert!(table.lines().next().is_some_and(|h| h.starts_with("METHOD")), "{table}");
    assert!(table.lines().any(|l| l.starts_with("POST") && l.contains("/api/users")), "{table}");

    let status = stdout_ok(&admin(&["status"]).await, "status");
    assert!(status.contains("liveness   200") && status.contains("readiness  200"), "{status}");
    assert!(status.contains("protocol   HTTP/1.1"), "{status}");

    // Readiness flips while the server drains.
    srv.state.set_shutting_down();
    let status = stdout_ok(&admin(&["status"]).await, "status while draining");
    assert!(status.contains("readiness  503"), "{status}");
    srv.shutdown().await;

    let down = admin(&["status"]).await;
    assert!(!down.status.success(), "no server: status fails");
}

/// The first deploy comes before the database: with `fly.toml`'s settings and no `DATABASE_URL`,
/// `mek serve` warns and answers the health check.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn serve_without_a_database_is_healthy_though_told_to_migrate() {
    use std::io::{BufRead as _, BufReader};
    let mut child = mek_testkit::spawn_group(
        std::process::Command::new(env!("CARGO_BIN_EXE_mek"))
            .args(["serve", "--addr", "127.0.0.1:0"])
            .env("MEK_MIGRATE_ON_BOOT", "true")
            .env_remove("DATABASE_URL")
            .env_remove("DATABASE_URL_DIRECT")
            .env_remove("VALKEY_URL")
            .env_remove("MEK_JOBS")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped()),
    )
    .expect("spawn mek serve");
    let stderr = child.child().stderr.take().expect("stderr");
    let (mut log, mut url) = (String::new(), None);
    for line in BufReader::new(stderr).lines() {
        let line = line.expect("a log line");
        log.push_str(&line);
        log.push('\n');
        if let Some((_, rest)) = line.split_once("listening on ") {
            url = rest.split_whitespace().next().map(str::to_owned);
            break;
        }
    }
    let url = url.unwrap_or_else(|| panic!("mek serve never listened:\n{log}"));
    assert!(log.contains("data is in memory"), "{log}");
    let health = client(ClientOptions::default()).get(&format!("{url}/healthz")).await.expect("healthz");
    assert_eq!(health.status, 200);
}

/// `mek migrate --fake` needs no database: the CI smoke for the migrate command.
#[tokio::test]
async fn migrate_fake_runs_without_a_database() {
    let migrate = |rest: &[&str]| mek_cli(["migrate", "--fake"].iter().chain(rest).map(ToString::to_string).collect());
    let embedded = mek_db::migrate::MIGRATIONS;
    let last = embedded.last().expect("migrations").version;

    let list = stdout_ok(&migrate(&["list"]).await, "list");
    assert_eq!(list.lines().count(), embedded.len(), "{list}");
    let status = stdout_ok(&migrate(&["status"]).await, "status");
    assert!(status.contains(&format!("version: none  dirty: false  pending: {}", embedded.len())), "{status}");
    let up = stdout_ok(&migrate(&["up"]).await, "up");
    assert!(up.contains(&format!("version: {last}  dirty: false  pending: 0")), "{up}");
    let one = stdout_ok(&migrate(&["up-one"]).await, "up-one");
    assert!(one.contains("version: 1  dirty: false"), "{one}");
    let forced = stdout_ok(&migrate(&["force", "none"]).await, "force none");
    assert!(forced.contains("forced to None"), "{forced}");

    let bad = migrate(&["force", "abc"]).await;
    assert!(!bad.status.success(), "a non-numeric version is rejected");
}

// ---------------------------------------------------------------------------------------------
// Data layer. Tests named `*_on_test_backend` run on the in-memory fakes by default and, when
// `MEK_TEST_DATABASE_URL` is set (feature `postgres`), on a throwaway database of their own
// (`mek_db::testdb`); CI's `check` job runs them on Postgres 17. A test
// that passes on the fake but fails on Postgres is a bug in the test, the code or the fake.
// The remaining Postgres/Valkey tests skip unless their `MEK_TEST_*` variable is set.
// ---------------------------------------------------------------------------------------------

#[cfg(any(feature = "postgres", feature = "valkey"))]
fn test_env(var: &str) -> Option<String> {
    let v = std::env::var(var).ok().filter(|v| !v.is_empty());
    if v.is_none() {
        eprintln!("skipping: {var} is not set");
    }
    v
}

#[cfg(feature = "postgres")]
type TestDb = mek_db::testdb::TestDatabase;
#[cfg(not(feature = "postgres"))]
type TestDb = std::convert::Infallible;

/// A fresh database when `MEK_TEST_DATABASE_URL` is set, else `None` (use the fakes).
#[cfg(feature = "postgres")]
async fn test_database() -> Option<TestDb> {
    let base = mek_db::testdb::url_from_env()?;
    Some(TestDb::create(&base).await.expect("create test database"))
}

#[cfg(not(feature = "postgres"))]
#[expect(clippy::unused_async, reason = "the same signature as the `postgres` build's, which awaits")]
async fn test_database() -> Option<TestDb> {
    if mek_db::testdb::url_from_env().is_some() {
        eprintln!("{} is set but feature `postgres` is off: running on the fakes", mek_db::testdb::ENV);
    }
    None
}

fn test_migrator(db: Option<&TestDb>) -> Box<dyn mek_db::migrate::Migrator> {
    match db {
        None => Box::new(mek_db::migrate::FakeMigrator::new(mek_db::migrate::MIGRATIONS)),
        #[cfg(feature = "postgres")]
        Some(db) => Box::new(mek_db::pg::PgMigrator::new(mek_db::pg::pool(db.url(), 4).expect("pool"))),
        #[cfg(not(feature = "postgres"))]
        Some(never) => match *never {},
    }
}

/// Migrations up → down → up, from an empty database.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn migrations_round_trip_on_test_backend() {
    use mek_db::migrate::MIGRATIONS;

    let db = test_database().await;
    let m = test_migrator(db.as_ref());
    // Only a real database has tables to look at; the fake tracks versions alone.
    #[cfg(feature = "postgres")]
    let pool = db.as_ref().map(|db| mek_db::pg::pool(db.url(), 1).expect("pool"));
    let users_table = async |expected: bool| {
        #[cfg(feature = "postgres")]
        if let Some(pool) = &pool {
            let c = pool.get().await.expect("conn");
            let row = c.query_one("SELECT to_regclass('users') IS NOT NULL", &[]).await.expect("to_regclass");
            assert_eq!(row.get::<_, bool>(0), expected, "users table exists");
        }
        let _ = expected;
    };
    let versions: Vec<i64> = MIGRATIONS.iter().map(|m| m.version).collect();
    let last = versions.last().copied();

    assert_eq!(m.status().await.map(|s| (s.current, s.dirty)), Ok((None, false)), "starts empty");
    assert_eq!(m.up_all().await, Ok(versions.clone()));
    let st = m.status().await.expect("status");
    assert_eq!((st.current, st.dirty, st.pending()), (last, false, vec![]));
    assert_eq!(m.up_one().await, Ok(None), "nothing left to apply");
    users_table(true).await;

    let mut downs = Vec::new();
    while let Some(v) = m.down_one().await.expect("down") {
        downs.push(v);
    }
    let expected: Vec<i64> = versions.iter().rev().skip(1).copied().collect();
    assert_eq!(downs, expected, "each down reports the version that becomes current");
    assert_eq!(m.status().await.map(|s| (s.current, s.dirty)), Ok((None, false)));
    users_table(false).await;

    assert_eq!(m.up_one().await, Ok(versions.first().copied()));
    assert_eq!(m.up_all().await, Ok(versions[1..].to_vec()));
}

/// The `UserStore` contract: `MemoryStore` by default, `PgUserStore` on a migrated database.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn user_store_on_test_backend() {
    use mek_server::{MemoryStore, NewUser, UserStore};

    let db = test_database().await;
    let store: Arc<dyn UserStore> = match &db {
        None => Arc::new(MemoryStore::default()),
        #[cfg(feature = "postgres")]
        Some(db) => {
            test_migrator(Some(db)).up_all().await.expect("migrate");
            Arc::new(mek_server::PgUserStore(mek_db::pg::pool(db.url(), 4).expect("pool")))
        }
        #[cfg(not(feature = "postgres"))]
        Some(never) => match *never {},
    };

    store.ping().await.expect("ping");
    assert_eq!(store.list(None, 10).await.expect("list empty"), vec![]);
    let ada = store.create(NewUser { name: "ada".into() }).await.expect("create");
    let grace = store.create(NewUser { name: "grace".into() }).await.expect("create");
    assert_eq!((ada.name.as_str(), grace.name.as_str()), ("ada", "grace"));
    assert!(grace.id > ada.id, "ids ascend");
    assert_eq!(store.list(None, 10).await.expect("list"), vec![ada.clone(), grace.clone()]);
    assert_eq!(store.list(Some(ada.id), 10).await.expect("list after"), vec![grace.clone()]);
    assert_eq!(store.list(None, 1).await.expect("list limit"), vec![ada]);
    assert_eq!(store.list(Some(grace.id), 10).await.expect("list past end"), vec![]);
}

/// TLS to Postgres: `MEK_TEST_DATABASE_TLS_URL` (`sslmode=require`) to a server whose self-signed
/// certificate is in `MEK_PG_CA`. The connection must be encrypted, and must fail without that CA.
#[cfg(feature = "postgres")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn postgres_over_tls_trusts_rb_pg_ca_only() {
    let Some(url) = test_env("MEK_TEST_DATABASE_TLS_URL") else { return };
    assert!(std::env::var_os("MEK_PG_CA").is_some(), "MEK_TEST_DATABASE_TLS_URL needs MEK_PG_CA");

    let pool = mek_db::pg::pool(&url, 1).expect("pool");
    let c = pool.get().await.expect("connect over TLS");
    let row = c.query_one("SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()", &[]).await.expect("pg_stat_ssl");
    assert!(row.get::<_, bool>(0), "connection is encrypted");

    let cfg: mek_db::pg::tokio_postgres::Config = url.parse().expect("url");
    let webpki_only = mek_tls::client_config(mek_tls::ClientOptions {
        trust: mek_tls::Trust::WebPki,
        alpn: vec![b"postgresql".to_vec()],
        identity: None,
    })
    .expect("client config");
    let r = cfg.connect(mek_db::pg::MakeRustls::new(webpki_only)).await;
    assert!(r.is_err(), "a self-signed server certificate is rejected without MEK_PG_CA");
}

/// `PgStore` against the same `Store` contract suite `MemStore` runs in-module (claims under
/// contention, uniqueness, retries, rescue, periodic exactly-once, clean, LISTEN wakeups), plus
/// transactional enqueue, on a database of its own.
#[cfg(feature = "postgres")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn postgres_job_store_meets_the_store_contract() {
    use mek_core::cache::BoxFut;
    use mek_db::migrate::Migrator;
    use mek_jobs::conformance::{Harness, run_all};
    use mek_jobs::{NewJob, PgStore, PingArgs, Store};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Pg {
        pool: mek_db::pg::Pool,
        store: Arc<dyn Store>,
    }
    impl Harness for Pg {
        fn fresh(&self) -> BoxFut<'_, Arc<dyn Store>> {
            Box::pin(async {
                let c = self.pool.get().await.expect("conn");
                c.batch_execute("TRUNCATE mek_job, mek_periodic").await.expect("truncate");
                self.store.clone()
            })
        }
        fn now(&self) -> SystemTime {
            UNIX_EPOCH + mek_core::clock::Clock::unix(&mek_core::clock::System)
        }
        // Moving every stored time back is moving the database's clock forward.
        fn advance(&self, d: Duration) -> BoxFut<'_, ()> {
            Box::pin(async move {
                let c = self.pool.get().await.expect("conn");
                let back = d.as_secs_f64();
                c.execute(
                    "UPDATE mek_job SET scheduled_at = scheduled_at - make_interval(secs => $1),
                         attempted_at = attempted_at - make_interval(secs => $1),
                         finalized_at = finalized_at - make_interval(secs => $1),
                         created_at = created_at - make_interval(secs => $1)",
                    &[&back],
                )
                .await
                .expect("shift jobs");
                c.execute("UPDATE mek_periodic SET next_run_at = next_run_at - make_interval(secs => $1)", &[&back])
                    .await
                    .expect("shift periodic");
            })
        }
    }

    let Some(db) = test_database().await else {
        eprintln!("skipping: {} is not set (MemStore runs the same suite in mek-jobs)", mek_db::testdb::ENV);
        return;
    };
    let url = db.url().to_string();
    let pool = mek_db::pg::pool(&url, 16).expect("pool");
    mek_db::pg::PgMigrator::new(pool.clone()).up_all().await.expect("migrate");

    let store: Arc<dyn Store> = Arc::new(PgStore::new(pool.clone(), Some(&url)).await.expect("store with LISTEN"));
    let h = Pg { pool: pool.clone(), store: store.clone() };
    run_all(&h).await;

    // insert_in: the job (and its wakeup) exist only if the caller's transaction commits.
    h.fresh().await;
    let job = || NewJob::from_args(&PingArgs { message: "tx".into() }, h.now()).expect("job");
    let mut c = pool.get().await.expect("conn");
    let tx = c.transaction().await.expect("begin");
    assert!(PgStore::insert_in(&*tx, &job()).await.expect("insert_in").is_some());
    tx.rollback().await.expect("rollback");
    assert_eq!(store.counts().await.expect("counts").available, 0, "rolled back: no job");
    let tx = c.transaction().await.expect("begin");
    let id = PgStore::insert_in(&*tx, &job()).await.expect("insert_in");
    tx.commit().await.expect("commit");
    assert!(id.is_some());
    assert_eq!(store.counts().await.expect("counts").available, 1, "committed: one job");
    drop(c);
}

#[cfg(feature = "valkey")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn valkey_cache_get_set_incr() {
    use mek_core::cache::Cache;

    let Some(url) = test_env("MEK_TEST_VALKEY_URL") else { return };
    let cache = mek_db::valkey::ValkeyCache::connect(&url).await.expect("connect");
    cache.ping().await.expect("ping");
    // Per-process keys: reruns against the same server don't see each other's values.
    let key = |name: &str| format!("mek-e2e:{}:{name}", std::process::id());

    assert_eq!(cache.get(&key("missing")).await, Ok(None));
    cache.set(&key("plain"), "v1".into(), None).await.expect("set");
    assert_eq!(cache.get(&key("plain")).await, Ok(Some("v1".into())));
    cache.set(&key("plain"), "v2".into(), None).await.expect("overwrite");
    assert_eq!(cache.get(&key("plain")).await, Ok(Some("v2".into())));
    cache.set(&key("ttl"), "x".into(), Some(Duration::from_secs(60))).await.expect("set with ttl");
    assert_eq!(cache.get(&key("ttl")).await, Ok(Some("x".into())));
    assert_eq!(cache.incr(&key("gen")).await, Ok(1));
    assert_eq!(cache.incr(&key("gen")).await, Ok(2));
    assert_eq!(cache.get(&key("gen")).await, Ok(Some("2".into())));
}

/// A file of this repository, by its path from the root.
fn repo_file(path: &str) -> String {
    let full = repo_root().join(path);
    std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("{}: {e}", full.display()))
}

/// The checkout this test runs in, read at run time. A path baked in with `env!` names the
/// checkout that compiled the binary, which a reused or seeded worktree can leave stale
/// (docs/development.md, "Working in several worktrees").
fn repo_root() -> std::path::PathBuf {
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    // Absolute: Bazel sets a path relative to the test's directory.
    std::path::absolute(&manifest).expect("an absolute manifest dir").join("../..")
}

/// Lines in Rust `source` that bake the manifest dir into a binary at compile time.
fn baked_manifest_dirs(source: &str) -> Vec<usize> {
    let needle = concat!("env!(", "\"CARGO_MANIFEST_DIR\")");
    source.lines().enumerate().filter(|(_, l)| l.contains(needle)).map(|(i, _)| i + 1).collect()
}

fn rust_sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if path.is_dir() {
            if name != "target" && name != "node_modules" {
                rust_sources(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") && name != "build.rs" {
            out.push(path);
        }
    }
}

/// One version per tool (ci/tools.txt): every tarball `scripts/cloud-env-setup.sh` and
/// `scripts/ci/actionlint.sh` download at the pinned version has a SHA-256 in ci/tools.sha256, so
/// bumping a version without its hash fails here, not on someone's new VM. ci.yml's `BUN_VERSION`
/// is the pinned bun too.
#[test]
fn tool_pins_agree_across_ci_and_the_setup_script() {
    let tools = repo_file("ci/tools.txt");
    let version = |tool: &str| {
        tools
            .lines()
            .filter(|l| !l.starts_with('#'))
            .find_map(|l| {
                let mut f = l.split_whitespace();
                (f.next() == Some(tool)).then(|| f.next().expect("a version").to_string())
            })
            .unwrap_or_else(|| panic!("ci/tools.txt: no {tool}"))
    };
    let sums = repo_file("ci/tools.sha256");
    let names: Vec<&str> = sums.lines().filter_map(|l| l.split_whitespace().nth(1)).collect();
    let (actionlint, binstall, shellcheck) = (version("actionlint"), version("cargo-binstall"), version("shellcheck"));
    let mut wants = Vec::new();
    for host in ["linux_amd64", "linux_arm64", "darwin_amd64", "darwin_arm64"] {
        wants.push(format!("actionlint_{actionlint}_{host}.tar.gz"));
    }
    for arch in ["x86_64", "aarch64"] {
        wants.push(format!("cargo-binstall-{binstall}-{arch}-unknown-linux-musl.tgz"));
        wants.push(format!("shellcheck-v{shellcheck}.linux.{arch}.tar.xz"));
    }
    let bun = version("bun");
    let workflow = repo_file(".github/workflows/ci.yml");
    let pinned: Vec<&str> = workflow.lines().filter_map(|l| l.trim().strip_prefix("BUN_VERSION:")).map(str::trim).collect();
    assert_eq!(pinned, [bun.as_str()], "ci.yml: BUN_VERSION vs ci/tools.txt");
    for arch in ["x64", "aarch64"] {
        wants.push(format!("bun-{bun}-linux-{arch}.zip"));
    }
    for want in &wants {
        assert!(names.contains(&want.as_str()), "ci/tools.sha256 has no {want}: add its SHA-256");
    }
}

/// MSRV policy (docs/development.md#msrv): `rust-version` is the pinned toolchain's minor version,
/// and clippy's `msrv` says the same, so a toolchain bump moves all three together.
#[test]
fn msrv_matches_the_pinned_toolchain() {
    fn quoted_value(file: &str, key: &str) -> String {
        let text = repo_file(file);
        let line = text.lines().find(|l| l.trim_start().starts_with(key)).unwrap_or_else(|| panic!("{file}: no {key}"));
        line.split('"').nth(1).unwrap_or_else(|| panic!("{file}: {key} is not quoted")).to_string()
    }
    let channel = quoted_value("rust-toolchain.toml", "channel");
    let minor: String = channel.split('.').take(2).collect::<Vec<_>>().join(".");
    let rust_version = quoted_value("Cargo.toml", "rust-version");
    let clippy_msrv = quoted_value("clippy.toml", "msrv");
    assert_eq!(rust_version, minor, "Cargo.toml rust-version vs rust-toolchain.toml channel {channel}");
    assert_eq!(clippy_msrv, rust_version, "clippy.toml msrv vs Cargo.toml rust-version");
}

/// The Bazel build (docs/bazel.md) names every crate and the toolchain a second time.
#[test]
fn bazel_names_every_crate_and_the_pinned_toolchain() {
    let module = repo_file("MODULE.bazel");
    let root = repo_file("BUILD.bazel");
    let mut crates = vec!["apps/mek".to_string()];
    for entry in std::fs::read_dir(repo_root().join("crates")).expect("read crates/").flatten() {
        if entry.path().join("Cargo.toml").is_file() {
            crates.push(format!("crates/{}", entry.file_name().to_string_lossy()));
        }
    }
    for krate in crates {
        assert!(module.contains(&format!("\"//{krate}:Cargo.toml\"")), "MODULE.bazel: no manifest for {krate}");
        assert!(root.contains(&format!("\"//{krate}:repo_files\"")), "BUILD.bazel: no repo_files for {krate}");
    }
    let toolchain = repo_file("rust-toolchain.toml");
    let channel = toolchain.lines().find(|l| l.starts_with("channel")).and_then(|l| l.split('"').nth(1)).expect("a channel");
    assert!(module.contains(&format!("versions = [\"{channel}\"]")), "MODULE.bazel: toolchain isn't {channel}");
}

#[test]
fn no_compile_time_manifest_dir_outside_build_scripts() {
    let root = repo_root();
    let mut files = Vec::new();
    for dir in ["apps", "crates"] {
        rust_sources(&root.join(dir), &mut files);
    }
    assert!(files.len() > 10, "found only {files:?}");
    let hits: Vec<String> = files
        .iter()
        .flat_map(|f| {
            let src = std::fs::read_to_string(f).unwrap_or_default();
            baked_manifest_dirs(&src).into_iter().map(move |n| format!("{}:{n}", f.display()))
        })
        .collect();
    assert!(hits.is_empty(), "read CARGO_MANIFEST_DIR at run time (std::env::var_os), not with env!: {hits:?}");
}

#[test]
fn baked_manifest_dir_is_found() {
    let src = concat!("let a = 1;\nlet p = env!(", "\"CARGO_MANIFEST_DIR\");\n");
    assert_eq!(baked_manifest_dirs(src), vec![2]);
    assert_eq!(baked_manifest_dirs("std::env::var_os(\"CARGO_MANIFEST_DIR\")"), [] as [usize; 0]);
}

/// `mek devup` drives the repo's `docker-compose.yml`; `mek devup env` must point at what it
/// publishes (same user, password, database and host ports).
#[test]
fn devup_env_matches_the_compose_file() {
    let compose = repo_file("docker-compose.yml");
    for service in ["postgres:", "valkey:", "otel-collector:", "api:"] {
        assert!(compose.contains(&format!("\n  {service}\n")), "compose file defines {service}");
    }
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_mek")).args(["devup", "env"]).output().expect("mek devup env");
    let env = String::from_utf8(out.stdout).expect("utf8");
    assert!(out.status.success());
    let mut checked = 0;
    for line in env.lines() {
        let (_, url) = line.split_once('=').expect("KEY=value");
        let (_, rest) = url.split_once("://").expect("scheme");
        let (auth, host) = rest.split_once('@').unwrap_or(("", rest));
        let port = host.split(['/', '?']).next().and_then(|h| h.rsplit_once(':')).map(|(_, p)| p).expect("port");
        assert!(compose.contains(&format!("\"127.0.0.1:{port}:{port}\"")), "{line}: compose publishes {port}");
        if let Some((user, pass)) = auth.split_once(':') {
            let db = host.split_once('/').and_then(|(_, d)| d.split('?').next()).expect("database");
            for want in [format!("POSTGRES_USER: {user}"), format!("POSTGRES_PASSWORD: {pass}"), format!("POSTGRES_DB: {db}")] {
                assert!(compose.contains(&want), "{line}: compose sets {want}");
            }
        }
        checked += 1;
    }
    assert_eq!(checked, 3, "{env}");
}

/// The hosted service is described in four places that only meet at deploy time: `fly.toml`, the
/// image, the deploy workflow and the owner's commands in docs/hosting.md.
#[test]
fn hosting_files_agree() {
    let fly = repo_file("fly.toml");
    let hosting = repo_file("docs/hosting.md");
    let deploy = repo_file(".github/workflows/deploy.yml");
    assert!(fly.contains("\napp = \"mek\"\n") && deploy.contains("--app mek "), "one Fly app name");
    assert!(fly.contains("MEK_ADDR = \"0.0.0.0:8080\"") && fly.contains("internal_port = 8080"), "Fly routes to the port mek listens on");
    let api = repo_file("crates/mek-server/src/api.rs");
    for health in ["path = \"/healthz\"", "path = \"/readyz\""] {
        if fly.contains(health) {
            let route = health.trim_start_matches("path = ");
            assert!(api.contains(&format!(".route({route}")), "fly.toml checks {route}, which mek doesn't serve");
        }
    }
    let dockerfile = fly.lines().find_map(|l| l.trim().strip_prefix("dockerfile = \"")?.strip_suffix('"')).expect("a dockerfile");
    assert!(repo_root().join(dockerfile).is_file(), "fly.toml builds {dockerfile}");
    for name in ["DATABASE_URL", "DATABASE_URL_DIRECT", "MEK_TOKEN_SECRET"] {
        assert!(hosting.contains(&format!("s/^/{name}=/")), "docs/hosting.md has no command that sets {name}");
        assert!(!fly.contains(&format!("{name} =")), "{name} is a secret, not a fly.toml setting");
    }
    assert!(
        deploy.contains("secrets.FLY_API_TOKEN") && hosting.contains("gh secret set FLY_API_TOKEN --env production"),
        "the deploy token"
    );
}

/// A fresh directory for one test, removed when it drops, on a failed assertion too (mek-testkit).
#[cfg(target_os = "linux")]
fn scratch(name: &str) -> mek_testkit::Scratch {
    mek_testkit::Scratch::new(&format!("e2e-{name}"))
}

/// Internal deps carry the workspace version exactly.
#[test]
fn internal_dependencies_are_pinned_to_the_workspace_version() {
    let root = repo_file("Cargo.toml");
    let version =
        root.split("[workspace.package]\nversion = \"").nth(1).and_then(|r| r.split('"').next()).expect("workspace.package.version");
    let pins: Vec<&str> = root.lines().filter(|l| l.starts_with("mek-") && l.contains("path = ")).collect();
    assert_ne!(pins, [] as [&str; 0]);
    for pin in pins {
        assert!(pin.contains(&format!("version = \"={version}\"")), "{pin}: pin it with version = \"={version}\"");
    }
}

/// AGENTS.md is read on every agent turn, so its size is a cost on every turn: it keeps its
/// sections in order and within a byte budget. Grow the rules by moving detail into docs/, not by
/// raising the budget.
#[test]
fn agents_md_keeps_its_sections_and_size_budget() {
    let agents = repo_file("AGENTS.md");
    let sections: Vec<&str> = agents.lines().filter_map(|l| l.strip_prefix("## ")).collect();
    assert_eq!(
        sections,
        ["Next", "Working rules", "Layout", "CI and deploys", "Build & validate", "Unsafe boundaries", "Map"],
        "AGENTS.md sections changed: update this list too"
    );
    let map = agents.find("\n## Map\n").expect("a Map section");
    let (rules, map) = (map, agents.len() - map);
    assert!(rules <= 7_500, "AGENTS.md rules are {rules} bytes, over the 7,500 budget");
    assert!(map <= 2_500, "AGENTS.md Map is {map} bytes, over the 2,500 budget: one line per crate");
}

/// The rows of the README table under `heading`: each row's first cell.
fn readme_table_keys(heading: &str) -> Vec<String> {
    let readme = repo_file("README.md");
    let at = readme.find(&format!("\n{heading}\n")).unwrap_or_else(|| panic!("README has no {heading}"));
    let body = &readme[at + heading.len() + 2..];
    let body = &body[..body.find("\n#").unwrap_or(body.len())];
    body.lines()
        .filter(|l| l.starts_with("| `"))
        .map(|l| l.trim_start_matches("| ").split(" |").next().unwrap_or_default().to_owned())
        .collect()
}

/// README "Commands" names every `mek` subcommand and no other: a hand-kept table that mirrors the
/// code drifts unless something checks it (AGENTS.md, "Layout").
#[test]
fn readme_command_table_matches_the_cli() {
    let help = std::process::Command::new(env!("CARGO_BIN_EXE_mek")).arg("--help").output().expect("mek --help");
    let help = String::from_utf8_lossy(&help.stdout);
    let commands = help.split("Commands:\n").nth(1).expect("mek --help lists commands");
    let mut cli: Vec<&str> =
        commands.lines().take_while(|l| l.starts_with("  ")).filter_map(|l| l.split_whitespace().next()).filter(|c| *c != "help").collect();
    let mut readme: Vec<String> = readme_table_keys("### Commands")
        .iter()
        .flat_map(|cell| cell.split("`mek ").skip(1).map(|c| c.split([' ', '`']).next().unwrap_or_default().to_owned()).collect::<Vec<_>>())
        .collect();
    cli.sort_unstable();
    readme.sort();
    assert_eq!(readme, cli, "README \"### Commands\" and `mek --help` list different subcommands");
}

/// README "API" lists every route the router serves and no other.
#[test]
fn readme_route_table_matches_the_router() {
    let src = repo_file("crates/mek-server/src/api.rs");
    let build = &src[src.find("fn build(").expect("api.rs has fn build")..];
    let build = &build[..build.find("\n}\n").expect("end of fn build")];
    // Routes before `let app` are nested under /api.
    let split = build.find("let app = Router::new()").expect("the top-level router");
    let mut router: Vec<String> = build
        .match_indices(".route(\"")
        .map(|(at, m)| {
            let path = &build[at + m.len()..];
            let path = &path[..path.find('"').expect("closing quote")];
            if at < split { format!("/api{path}") } else { path.to_owned() }
        })
        .collect();
    let mut readme: Vec<String> = readme_table_keys("### API")
        .iter()
        .flat_map(|cell| {
            cell.split('`')
                .filter_map(|code| code.split_whitespace().last().filter(|p| p.starts_with('/')))
                .map(|p| p.split('?').next().unwrap_or_default().to_owned())
                .collect::<Vec<_>>()
        })
        .collect();
    router.sort();
    readme.sort();
    readme.dedup();
    assert_eq!(readme, router, "README \"### API\" and the router (mek-server api.rs) list different routes");
}

/// Runs `git args` in `dir`; panics on failure. Returns stdout.
#[cfg(unix)]
fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").args(args).current_dir(dir).output().expect("run git");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// The license is chosen once, in root Cargo.toml (`scripts/template/init.py --license` switches
/// it): every manifest that names one, the license files and every crate's links to them, the
/// README's License section, CONTRIBUTING and `deny.toml`'s allow list must all say the same.
#[test]
#[cfg(unix)]
fn license_is_one_choice_everywhere() {
    let root = repo_root();
    let manifest_license =
        |text: &str| text.lines().find_map(|l| l.strip_prefix("license = \"").and_then(|l| l.strip_suffix('"')).map(str::to_owned));
    let spdx = manifest_license(&repo_file("Cargo.toml")).expect("root Cargo.toml sets license");
    let files: Vec<&str> = match spdx.as_str() {
        "MIT OR Apache-2.0" => vec!["LICENSE-MIT", "LICENSE-APACHE"],
        "MIT" => vec!["LICENSE-MIT"],
        "Apache-2.0" => vec!["LICENSE-APACHE"],
        other => panic!("license {other:?}: init.py --license knows MIT, Apache-2.0 and MIT OR Apache-2.0"),
    };

    let tracked = git(&root, &["ls-files"]);
    let mut crate_dirs = std::collections::BTreeMap::<&str, Vec<&str>>::new();
    for path in tracked.lines() {
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        if name == "Cargo.toml" {
            if let Some(own) = manifest_license(&repo_file(path)) {
                assert_eq!(own, spdx, "{path}: license differs from root Cargo.toml's");
            }
        } else if name.starts_with("LICENSE") {
            assert!(files.contains(&name), "{path}: {spdx} has no {name}; init.py --license removes it");
            crate_dirs.entry(dir).or_default().push(name);
        }
    }
    for (dir, mut have) in crate_dirs {
        have.sort_unstable();
        let mut want = files.clone();
        want.sort_unstable();
        assert_eq!(have, want, "{dir:?}: license files");
    }

    let readme = repo_file("README.md");
    let section = readme.split("\n## License\n").nth(1).expect("README has a License section");
    let section = section.split("\n## ").next().unwrap_or(section);
    for name in ["LICENSE-MIT", "LICENSE-APACHE"] {
        let linked = section.contains(&format!("]({name})"));
        assert_eq!(linked, files.contains(&name), "README's License section and {name} for {spdx}");
    }
    let contributing = repo_file("CONTRIBUTING.md").replace('\n', " ");
    assert!(contributing.contains(&format!("licensed under {spdx}, as in")), "CONTRIBUTING.md names {spdx}");
    let deny = repo_file("deny.toml");
    for id in spdx.split(" OR ") {
        assert!(deny.contains(&format!("\"{id}\",")), "deny.toml's license allow list lacks {id}");
    }
}

/// `scripts/leak-check.sh <cmd>` with its own temp dir, so the entries these checks plant never
/// reach the real one and other tests' scratch dirs never count.
#[cfg(target_os = "linux")]
fn leak_check(tmp: &std::path::Path, script: &str) -> (Option<i32>, String) {
    leak_check_in(tmp, tmp, script)
}

/// `leak_check` with `dirs` as the directory it searches and `tmp` as the command's `TMPDIR`.
#[cfg(target_os = "linux")]
fn leak_check_in(tmp: &std::path::Path, dirs: &std::path::Path, script: &str) -> (Option<i32>, String) {
    let out = std::process::Command::new(repo_root().join("scripts/leak-check.sh"))
        .args(["sh", "-c", script])
        .env("TMPDIR", tmp)
        .env("LEAK_CHECK_DIRS", dirs)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run leak-check.sh");
    (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
#[cfg(target_os = "linux")]
fn leak_check_fails_a_run_that_leaves_a_dir_or_a_process() {
    let tmp = scratch("leak-check");
    let (code, err) = leak_check(&tmp, "mkdir \"$TMPDIR/mek-test-made-and-removed\"; rmdir \"$TMPDIR/mek-test-made-and-removed\"");
    assert_eq!(code, Some(0), "{err}");

    let (code, err) = leak_check(&tmp, "exit 7");
    assert_eq!(code, Some(7), "the command's own failure wins: {err}");

    let (code, err) = leak_check(&tmp, "mkdir \"$TMPDIR/mek-test-left-behind\" \"$TMPDIR/other\"");
    assert_eq!(code, Some(3), "{err}");
    assert!(err.contains("mek-test-left-behind") && !err.contains("other"), "only `mek-test-` entries count: {err}");

    // A directory given as a symlink is searched too: macOS's /tmp is one (-> private/tmp).
    let real = tmp.join("real");
    let link = tmp.join("link");
    std::fs::create_dir(&real).expect("mkdir real");
    std::os::unix::fs::symlink(&real, &link).expect("symlink");
    let (code, err) = leak_check_in(&real, &link, "mkdir \"$TMPDIR/mek-test-behind-a-link\"");
    assert_eq!(code, Some(3), "{err}");
    assert!(err.contains("mek-test-behind-a-link"), "{err}");

    // The bug behind #69: a shell stopped by pid orphans its child, which let go of the output,
    // so nextest's leak-timeout can't see it. The sweep lists the `sleep` and kills it.
    let (code, err) = leak_check(&tmp, "sleep 600 >/dev/null 2>&1 & exit 0");
    assert_eq!(code, Some(3), "{err}");
    assert!(err.contains("sleep 600"), "{err}");
}

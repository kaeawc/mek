//! [`FlyProvider`]: machines on [Fly Machines](https://fly.io/docs/machines/api/), in one Fly app.
//!
//! A machine is made for one job and started at once, with the job's id in its metadata
//! (`mek_job`), `auto_destroy` on and `restart` set to `no`, as docs/design.md says ("No machine
//! lost or doubled"). Stopping it therefore removes it too. What it cost is its size's price for
//! the time between its `start` event and its `exit`, or until now while it runs: Fly bills a
//! performance machine by the second while it runs, and a machine mek starts runs once.
//!
//! Each call is one request to `api.machines.dev`: start is a create, stop a stop, status a get
//! (which carries the events). [`FlyProvider::machines_for`] is one list call, filtered by the
//! job's id, for the sweep. The token goes in the `Authorization` header and nowhere else: it is
//! not in [`FlyProvider`]'s `Debug`, and no error carries a response body that could echo it.
#![deny(clippy::arithmetic_side_effects)]

use std::future::Future;
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderName, HeaderValue, Method, header};
use mek_core::clock::SharedClock;
use serde::Deserialize;
use serde_json::json;

use crate::money::{Cents, Size};
use crate::provider::{Job, List, Listed, MachineId, Provider, ProviderError, State, Status};

/// Fly's Machines API.
pub const API: &str = "https://api.machines.dev";

/// The metadata key that names a machine's job.
pub const JOB_KEY: &str = "mek_job";

/// The most of a response mek reads from Fly; a machine with its events is a few KiB.
pub const MAX_BODY: usize = 1 << 20;

/// A request's answer: the status and the body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    /// The HTTP status.
    pub status: u16,
    /// The body.
    pub body: Bytes,
}

/// Sends a request to Fly: [`mek_client::HttpClient`], or a fake in tests. An `Err` means no answer
/// came, such as a timeout: the request may or may not have taken effect.
pub trait Http: Send + Sync {
    /// Sends `method` to `url` with `headers` and `body`.
    fn send(
        &self,
        method: Method,
        url: &str,
        headers: &[(HeaderName, HeaderValue)],
        body: Option<Bytes>,
    ) -> impl Future<Output = Result<Answer, String>> + Send;
}

impl Http for mek_client::HttpClient {
    async fn send(&self, method: Method, url: &str, headers: &[(HeaderName, HeaderValue)], body: Option<Bytes>) -> Result<Answer, String> {
        let r = mek_client::HttpClient::send(self, method, url, headers, body).await.map_err(|e| e.to_string())?;
        Ok(Answer { status: r.status.as_u16(), body: r.body })
    }
}

/// What every machine of a [`FlyProvider`] runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    /// The image, pinned by digest: `registry.fly.io/<app>@sha256:…`.
    pub image: String,
    /// The region, such as `iad`.
    pub region: String,
    /// The command, with `MEK_JOB` in its environment naming the job.
    pub cmd: Vec<String>,
}

/// Machines in one Fly app, with a token that may manage it.
pub struct FlyProvider<H> {
    http: H,
    clock: SharedClock,
    app: String,
    auth: HeaderValue,
    template: Template,
    api: String,
}

impl<H> std::fmt::Debug for FlyProvider<H> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FlyProvider").field("app", &self.app).field("template", &self.template).finish_non_exhaustive()
    }
}

/// Why a [`FlyProvider`] can't be made. Neither says anything of the token but that it is wrong.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    /// An app name is lowercase letters, digits and `-`.
    #[error("not a Fly app name: {0:?}")]
    App(String),
    /// The token isn't a header value.
    #[error("the Fly token is malformed")]
    Token,
}

impl<H: Http> FlyProvider<H> {
    /// Machines in `app`, managed with `token` (a deploy token, `FlyV1 …`, or a bare one sent as
    /// `Bearer`), each made from `template`.
    pub fn new(http: H, clock: SharedClock, app: &str, token: &str, template: Template) -> Result<Self, ConfigError> {
        if !is_name(app) {
            return Err(ConfigError::App(app.to_owned()));
        }
        let token = token.trim();
        let scheme = if token.starts_with("FlyV1 ") || token.starts_with("Bearer ") { "" } else { "Bearer " };
        let mut auth = HeaderValue::from_str(&format!("{scheme}{token}")).map_err(|_| ConfigError::Token)?;
        auth.set_sensitive(true);
        Ok(FlyProvider { http, clock, app: app.to_owned(), auth, template, api: API.to_owned() })
    }

    /// Sends to `base` instead of [`API`], for a fake Fly.
    #[must_use]
    pub fn with_api(mut self, base: &str) -> Self {
        base.trim_end_matches('/').clone_into(&mut self.api);
        self
    }

    /// The app's machines that were made for `job_id`, destroyed ones included: what the sweep
    /// asks after a start whose outcome is unknown.
    pub async fn machines_for(&self, job_id: &str) -> Result<Vec<MachineId>, ProviderError> {
        if !is_job_id(job_id) {
            return Err(ProviderError::Refused(format!("not a job id: {job_id:?}")));
        }
        let path = format!("?include_deleted=true&metadata.{JOB_KEY}={job_id}");
        let a = self.call(Method::GET, &path, None).await?;
        if a.status != 200 {
            return Err(ProviderError::Failed(format!("listing machines answered {}", a.status)));
        }
        let list: Vec<Machine> = parse(&a.body)?;
        Ok(list.into_iter().filter(|m| m.metadata(JOB_KEY) == Some(job_id)).map(|m| MachineId(m.id)).collect())
    }

    async fn call(&self, method: Method, path: &str, body: Option<serde_json::Value>) -> Result<Answer, ProviderError> {
        let url = format!("{}/v1/apps/{}/machines{path}", self.api, self.app);
        let mut headers = vec![(header::AUTHORIZATION, self.auth.clone())];
        let body = match body {
            Some(v) => {
                headers.push((header::CONTENT_TYPE, HeaderValue::from_static("application/json")));
                Some(Bytes::from(v.to_string()))
            }
            None => None,
        };
        self.http.send(method, &url, &headers, body).await.map_err(ProviderError::Failed)
    }

    async fn get(&self, id: &MachineId) -> Result<Machine, ProviderError> {
        check_id(id)?;
        let a = self.call(Method::GET, &format!("/{id}"), None).await?;
        match a.status {
            200 => parse(&a.body),
            404 => Err(ProviderError::Unknown(id.clone())),
            s => Err(ProviderError::Failed(format!("getting machine {id} answered {s}"))),
        }
    }

    fn create_body(&self, job: &Job) -> Result<serde_json::Value, ProviderError> {
        let guest = guest(job.size).ok_or_else(|| ProviderError::Refused(format!("no Fly size {}", job.size.name)))?;
        let mut env = serde_json::Map::new();
        for (name, value) in &job.env {
            env.insert(name.clone(), json!(value));
        }
        env.insert("MEK_JOB".to_owned(), json!(job.id));
        env.insert("MEK_TIME_LIMIT".to_owned(), json!(job.time_limit.as_secs().to_string()));
        Ok(json!({
            "region": self.template.region,
            "config": {
                "image": self.template.image,
                "guest": guest,
                "auto_destroy": true,
                "restart": { "policy": "no" },
                "metadata": { JOB_KEY: job.id },
                "env": env,
                "init": { "cmd": self.template.cmd },
            },
        }))
    }
}

impl<H: Http> Provider for FlyProvider<H> {
    async fn start(&self, job: &Job) -> Result<MachineId, ProviderError> {
        if !is_job_id(&job.id) {
            return Err(ProviderError::Refused(format!("not a job id: {:?}", job.id)));
        }
        let body = self.create_body(job)?;
        let a = self.call(Method::POST, "", Some(body)).await?;
        match a.status {
            200 | 201 => {
                let m: Machine = parse(&a.body)?;
                let id = MachineId(m.id);
                check_id(&id).map_err(|_| ProviderError::Failed("Fly answered an odd machine id".to_owned()))?;
                Ok(id)
            }
            // A gateway that timed out or an error of Fly's own may have made the machine.
            s if s >= 500 || s == 408 => Err(ProviderError::Failed(format!("creating a machine answered {s}"))),
            s => Err(ProviderError::Refused(format!("creating a machine answered {s}"))),
        }
    }

    async fn stop(&self, id: &MachineId) -> Result<(), ProviderError> {
        check_id(id)?;
        let a = self.call(Method::POST, &format!("/{id}/stop"), None).await?;
        match a.status {
            200 => Ok(()),
            404 => Err(ProviderError::Unknown(id.clone())),
            // Fly refuses to stop a machine that isn't running: if it is stopped or gone, so be it.
            s => match self.get(id).await?.state() {
                State::Stopped => Ok(()),
                _ => Err(ProviderError::Failed(format!("stopping machine {id} answered {s}"))),
            },
        }
    }

    async fn status(&self, id: &MachineId) -> Result<Status, ProviderError> {
        let m = self.get(id).await?;
        let state = m.state();
        let now = u64::try_from(self.clock.unix().as_millis()).unwrap_or(u64::MAX);
        let size = m.size().ok_or_else(|| ProviderError::Failed(format!("machine {id} is of a size mek has no price for")))?;
        Ok(Status { state, cost: m.cost(size, state, now) })
    }
}

impl<H: Http> List for FlyProvider<H> {
    /// One list call: the app's machines that aren't destroyed, each with its `mek_job` if it has one.
    async fn list(&self) -> Result<Vec<Listed>, ProviderError> {
        let a = self.call(Method::GET, "", None).await?;
        if a.status != 200 {
            return Err(ProviderError::Failed(format!("listing machines answered {}", a.status)));
        }
        let list: Vec<Machine> = parse(&a.body)?;
        let listed = list.into_iter().map(|m| {
            let job = m.metadata(JOB_KEY).map(str::to_owned);
            Listed { state: m.state(), job, id: MachineId(m.id) }
        });
        Ok(listed.collect())
    }
}

/// The guest Fly gives `size`, or `None` for a size Fly doesn't have.
pub fn guest(size: Size) -> Option<serde_json::Value> {
    let (cpus, memory_mb) = match size.name {
        "performance-2x" => (2, 4096),
        "performance-8x" => (8, 16384),
        _ => return None,
    };
    Some(json!({ "cpu_kind": "performance", "cpus": cpus, "memory_mb": memory_mb }))
}

/// The size that Fly's guest is, if it is one mek prices.
fn size_of(cpu_kind: &str, cpus: u32) -> Option<Size> {
    match (cpu_kind, cpus) {
        ("performance", 2) => Some(Size::PERFORMANCE_2X),
        ("performance", 8) => Some(Size::PERFORMANCE_8X),
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
struct Machine {
    id: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    config: Option<Config>,
    #[serde(default)]
    events: Vec<Event>,
}

#[derive(Debug, Default, Deserialize)]
struct Config {
    #[serde(default)]
    metadata: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    guest: Option<Guest>,
}

#[derive(Debug, Deserialize)]
struct Guest {
    #[serde(default)]
    cpu_kind: String,
    #[serde(default)]
    cpus: u32,
}

#[derive(Debug, Deserialize)]
struct Event {
    #[serde(rename = "type", default)]
    kind: String,
    /// Milliseconds since the Unix epoch.
    #[serde(default)]
    timestamp: u64,
}

impl Machine {
    fn metadata(&self, key: &str) -> Option<&str> {
        self.config.as_ref()?.metadata.get(key).map(String::as_str)
    }

    fn size(&self) -> Option<Size> {
        let g = self.config.as_ref()?.guest.as_ref()?;
        size_of(&g.cpu_kind, g.cpus)
    }

    /// Fly's states: `created`, `starting`, `started`, `stopping`, `stopped`, `suspended`,
    /// `replacing`, `destroying`, `destroyed`. One Fly doesn't name yet counts as still costing.
    fn state(&self) -> State {
        match self.state.as_str() {
            "created" | "starting" | "replacing" => State::Starting,
            "started" => State::Running,
            "stopped" | "suspended" | "destroyed" => State::Stopped,
            _ => State::Stopping,
        }
    }

    /// What it has cost by `now_ms`: `size`'s price from its first `start` event to its last `exit`
    /// once stopped, or to `now_ms` while it may still run. A machine with no `start` cost nothing.
    fn cost(&self, size: Size, state: State, now_ms: u64) -> Cents {
        let Some(start) = self.events.iter().filter(|e| e.kind == "start").map(|e| e.timestamp).min() else {
            return Cents::ZERO;
        };
        let exit = self.events.iter().filter(|e| e.kind == "exit" || e.kind == "destroy").map(|e| e.timestamp).max();
        let end = match (state, exit) {
            (State::Stopped, Some(exit)) => exit,
            _ => now_ms,
        };
        let ran = Duration::from_millis(end.saturating_sub(start));
        size.cost(ran).unwrap_or(Cents(u64::MAX))
    }
}

fn parse<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, ProviderError> {
    serde_json::from_slice(body).map_err(|e| ProviderError::Failed(format!("Fly's answer didn't parse: {e}")))
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 63 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A job id goes in a query and in metadata as it is, so it is letters, digits, `-` and `_`.
fn is_job_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn check_id(id: &MachineId) -> Result<(), ProviderError> {
    let ok = !id.0.is_empty() && id.0.len() <= 64 && id.0.bytes().all(|b| b.is_ascii_alphanumeric());
    if ok { Ok(()) } else { Err(ProviderError::Unknown(id.clone())) }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use mek_core::clock::{Fake, lock};

    use super::*;
    use crate::fake::ready;

    /// A request: its method, URL, `Authorization` and body.
    type Sent = (Method, String, Option<String>, Option<String>);

    /// A fake Fly: answers from a queue, and keeps what it was sent.
    #[derive(Default)]
    struct Fly {
        answers: Mutex<Vec<Result<Answer, String>>>,
        sent: Mutex<Vec<Sent>>,
    }

    impl Fly {
        fn answer(&self, status: u16, body: serde_json::Value) {
            lock(&self.answers).push(Ok(Answer { status, body: Bytes::from(body.to_string()) }));
        }

        fn no_answer(&self) {
            lock(&self.answers).push(Err("timed out".to_owned()));
        }
    }

    impl Http for Arc<Fly> {
        fn send(
            &self,
            method: Method,
            url: &str,
            headers: &[(HeaderName, HeaderValue)],
            body: Option<Bytes>,
        ) -> impl Future<Output = Result<Answer, String>> + Send {
            let auth = headers.iter().find(|(k, _)| k == header::AUTHORIZATION).map(|(_, v)| v.to_str().unwrap_or_default().to_owned());
            let body = body.map(|b| String::from_utf8_lossy(&b).into_owned());
            lock(&self.sent).push((method, url.to_owned(), auth, body));
            let mut answers = lock(&self.answers);
            let a = if answers.is_empty() { Err("no answer queued".to_owned()) } else { answers.remove(0) };
            std::future::ready(a)
        }
    }

    const T0: u64 = 1_766_000_000;

    fn provider() -> (Arc<Fly>, Arc<Fake>, FlyProvider<Arc<Fly>>) {
        let fly = Arc::new(Fly::default());
        let clock = Arc::new(Fake::at_unix(T0));
        let template = Template {
            image: "registry.fly.io/simee-runners@sha256:ab".to_owned(),
            region: "iad".to_owned(),
            cmd: vec!["mek".to_owned(), "job".to_owned()],
        };
        let p = FlyProvider::new(fly.clone(), clock.clone(), "simee-runners", "FlyV1 fm2_secret", template).expect("config");
        (fly, clock, p)
    }

    fn job() -> Job {
        let env = [("MEK_URL", "https://mek.example"), ("MEK_JOB_TOKEN", "t0ken"), ("MEK_JOB", "another")];
        let env = env.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        Job { id: "run1-linux".to_owned(), size: Size::PERFORMANCE_8X, time_limit: Duration::from_mins(30), env }
    }

    fn machine(state: &str, events: serde_json::Value) -> serde_json::Value {
        json!({
            "id": "148e21ea7e5089",
            "state": state,
            "config": { "guest": { "cpu_kind": "performance", "cpus": 8, "memory_mb": 16384 }, "metadata": { JOB_KEY: "run1-linux" } },
            "events": events,
        })
    }

    #[test]
    fn a_start_creates_one_machine_that_removes_itself_and_never_restarts() {
        let (fly, _, p) = provider();
        fly.answer(200, machine("created", json!([])));
        assert_eq!(ready(p.start(&job())), Ok(MachineId("148e21ea7e5089".to_owned())));
        let sent = lock(&fly.sent);
        let (method, url, auth, body) = &sent[0];
        assert_eq!(*method, Method::POST);
        assert_eq!(url, "https://api.machines.dev/v1/apps/simee-runners/machines");
        assert_eq!(auth.as_deref(), Some("FlyV1 fm2_secret"));
        let body: serde_json::Value = serde_json::from_str(body.as_deref().expect("body")).expect("json");
        assert_eq!(body["region"], "iad");
        assert_eq!(body["config"]["auto_destroy"], true);
        assert_eq!(body["config"]["restart"]["policy"], "no");
        assert_eq!(body["config"]["metadata"][JOB_KEY], "run1-linux");
        assert_eq!(body["config"]["env"]["MEK_JOB"], "run1-linux", "the job's own id, whatever its env says");
        assert_eq!(body["config"]["env"]["MEK_URL"], "https://mek.example");
        assert_eq!(body["config"]["env"]["MEK_JOB_TOKEN"], "t0ken");
        assert_eq!(body["config"]["env"]["MEK_TIME_LIMIT"], "1800");
        assert_eq!(body["config"]["guest"], json!({ "cpu_kind": "performance", "cpus": 8, "memory_mb": 16384 }));
        assert_eq!(sent.len(), 1, "one request");
    }

    #[test]
    fn a_start_that_got_no_answer_or_a_5xx_may_have_made_a_machine_a_4xx_did_not() {
        let (fly, _, p) = provider();
        fly.no_answer();
        fly.answer(502, json!({}));
        fly.answer(422, json!({ "error": "invalid image" }));
        assert!(matches!(ready(p.start(&job())), Err(ProviderError::Failed(_))));
        assert!(matches!(ready(p.start(&job())), Err(ProviderError::Failed(_))));
        let refused = ready(p.start(&job()));
        assert_eq!(refused, Err(ProviderError::Refused("creating a machine answered 422".to_owned())));
    }

    #[test]
    fn odd_job_ids_and_sizes_are_refused_before_any_request() {
        let (fly, _, p) = provider();
        let mut j = job();
        j.id = "a&b=c".to_owned();
        assert!(matches!(ready(p.start(&j)), Err(ProviderError::Refused(_))));
        let mut j = job();
        j.size = Size { name: "shared-cpu-1x", cents_per_hour: 1 };
        assert!(matches!(ready(p.start(&j)), Err(ProviderError::Refused(_))));
        assert!(matches!(ready(p.machines_for("x y")), Err(ProviderError::Refused(_))));
        assert!(lock(&fly.sent).is_empty());
    }

    #[test]
    fn a_running_machine_costs_from_its_start_until_now_and_a_stopped_one_until_its_exit() {
        let (fly, clock, p) = provider();
        let start = T0 * 1000;
        let id = MachineId("148e21ea7e5089".to_owned());
        // 10 minutes of performance-8x at 37 cents an hour: 6.17, so 7 cents.
        clock.advance(Duration::from_secs(600));
        fly.answer(
            200,
            machine("started", json!([{ "type": "launch", "timestamp": start - 2000 }, { "type": "start", "timestamp": start }])),
        );
        assert_eq!(ready(p.status(&id)), Ok(Status { state: State::Running, cost: Cents(7) }));
        // It exited after 5 minutes; the clock has moved on, the cost has not.
        let events = json!([{ "type": "start", "timestamp": start }, { "type": "exit", "timestamp": start + 300_000 }, { "type": "destroy", "timestamp": start + 301_000 }]);
        fly.answer(200, machine("destroyed", events));
        assert_eq!(ready(p.status(&id)), Ok(Status { state: State::Stopped, cost: Cents(4) }));
        fly.answer(200, machine("created", json!([])));
        assert_eq!(ready(p.status(&id)), Ok(Status { state: State::Starting, cost: Cents::ZERO }));
    }

    #[test]
    fn stopping_a_stopped_machine_succeeds_and_an_unknown_one_says_so() {
        let (fly, _, p) = provider();
        let id = MachineId("148e21ea7e5089".to_owned());
        fly.answer(200, json!({ "ok": true }));
        assert_eq!(ready(p.stop(&id)), Ok(()));
        fly.answer(412, json!({ "error": "machine not in a state to stop" }));
        fly.answer(200, machine("destroyed", json!([])));
        assert_eq!(ready(p.stop(&id)), Ok(()));
        fly.answer(404, json!({}));
        assert_eq!(ready(p.stop(&id)), Err(ProviderError::Unknown(id.clone())));
        assert_eq!(lock(&fly.sent)[0].1, "https://api.machines.dev/v1/apps/simee-runners/machines/148e21ea7e5089/stop");
        let odd = MachineId("../apps".to_owned());
        assert_eq!(ready(p.stop(&odd)), Err(ProviderError::Unknown(odd.clone())));
    }

    #[test]
    fn the_sweep_finds_a_jobs_machines_by_metadata_and_ignores_others() {
        let (fly, _, p) = provider();
        let other = json!({ "id": "e2865013", "state": "started", "config": { "metadata": { "fly_process_group": "app" } } });
        fly.answer(200, json!([machine("destroyed", json!([])), other]));
        assert_eq!(ready(p.machines_for("run1-linux")), Ok(vec![MachineId("148e21ea7e5089".to_owned())]));
        let url = &lock(&fly.sent)[0].1;
        assert_eq!(url, "https://api.machines.dev/v1/apps/simee-runners/machines?include_deleted=true&metadata.mek_job=run1-linux");
    }

    #[test]
    fn a_listing_names_each_machines_job_and_leaves_others_without_one() {
        let (fly, _, p) = provider();
        let other = json!({ "id": "e2865013", "state": "started", "config": { "metadata": { "fly_process_group": "app" } } });
        fly.answer(200, json!([machine("started", json!([])), other]));
        let listed = ready(p.list()).expect("list");
        assert_eq!(
            listed,
            vec![
                Listed { id: MachineId("148e21ea7e5089".to_owned()), job: Some("run1-linux".to_owned()), state: State::Running },
                Listed { id: MachineId("e2865013".to_owned()), job: None, state: State::Running },
            ]
        );
        assert_eq!(lock(&fly.sent)[0].1, "https://api.machines.dev/v1/apps/simee-runners/machines");
    }

    #[test]
    fn the_token_is_never_in_debug_and_a_bare_one_is_sent_as_bearer() {
        let (_, clock, p) = provider();
        assert!(!format!("{p:?}").contains("fm2_secret"));
        let fly = Arc::new(Fly::default());
        let template = Template { image: "i".to_owned(), region: "iad".to_owned(), cmd: vec![] };
        let p = FlyProvider::new(fly.clone(), clock, "mek", "tok", template.clone()).expect("config").with_api("http://127.0.0.1:9/");
        fly.answer(404, json!({}));
        let _ = ready(p.status(&MachineId("abc".to_owned())));
        let sent = lock(&fly.sent);
        assert_eq!(sent[0].1, "http://127.0.0.1:9/v1/apps/mek/machines/abc");
        assert_eq!(sent[0].2.as_deref(), Some("Bearer tok"));
        let bad = FlyProvider::new(fly.clone(), Arc::new(Fake::at_unix(T0)), "Mek!", "tok", template.clone());
        assert_eq!(bad.err(), Some(ConfigError::App("Mek!".to_owned())));
        let bad = FlyProvider::new(fly.clone(), Arc::new(Fake::at_unix(T0)), "mek", "a\nb", template);
        assert_eq!(bad.err(), Some(ConfigError::Token));
    }
}

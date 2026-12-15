//! A GitHub in memory, as strict as the real one about who asks and for what.

use crate::PERMISSIONS;
use crate::api::{Http, MAX_ANSWER};
use crate::credentials::AppKey;
#[cfg(test)]
use crate::settings::Repository;
use crate::settings::Settings;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use mek_client::Response;
use mek_core::clock::{SharedClock, lock};
use ring::{hmac, signature};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

/// The one repository the fake has.
pub const REPOSITORY: &str = "octo/repo";
/// The webhook secret deliveries are signed with.
pub const SECRET: &str = "a-webhook-secret-for-tests";
const DEFAULT_BRANCH: &str = "trunk";
/// The repository's number.
pub(crate) const REPOSITORY_ID: u64 = 9001;
const APP_ID: u64 = 4242;
const INSTALLATION: u64 = 77;

/// The repository, as mek's settings have it.
#[cfg(test)]
pub(crate) fn repository() -> Repository {
    Repository::parse(REPOSITORY).expect("a name")
}

/// A commit's id, made from a number.
pub fn sha(n: u8) -> String {
    format!("{n:040x}")
}

/// The body of a `pull_request` event.
pub fn delivery(action: &str, number: u64) -> Vec<u8> {
    json!({
        "action": action,
        "number": number,
        // What the event says about the commits is wrong on purpose: mek has to ask.
        "pull_request": {"state": "open", "head": {"sha": sha(0xee)}, "base": {"sha": sha(0xef)}},
        "repository": {"full_name": REPOSITORY},
        "installation": {"id": INSTALLATION},
    })
    .to_string()
    .into_bytes()
}

/// The `X-Hub-Signature-256` header GitHub sends with `body`.
pub fn sign(body: &[u8]) -> String {
    let tag = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, SECRET.as_bytes()), body);
    format!("sha256={}", tag.as_ref().iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// Something to go wrong with a later request.
pub enum Trouble {
    /// The next request gets this status and has no effect.
    Status(u16),
    /// The next request for this method and path works, but its answer doesn't arrive.
    LostAfter(&'static str),
    /// The next request gets this status with these headers.
    Limited(u16, Vec<(&'static str, u64)>),
    /// The next check that is posted comes just after this one, from another mek.
    Overtaken(Value),
    /// Every request for a path that starts like this fails from now on.
    Broken(&'static str),
    /// The next token comes as bare text, which a careless error message would quote.
    TokenAsText,
}

/// GitHub's merge of a pull request into its target: made as a commit, a conflict, or not made yet.
enum Merge {
    Pending,
    Conflict,
    Made(String),
}

struct Pull {
    open: bool,
    target: String,
    head: String,
    base: String,
    merge_base: String,
    /// GitHub's merge into the target.
    merge: Merge,
    fork: bool,
    labels: Vec<String>,
}

#[derive(Default)]
struct State {
    pulls: BTreeMap<u64, Pull>,
    /// The files at each commit, by commit and path.
    files: BTreeMap<(String, String), Vec<u8>>,
    /// Each commit's parents, for those that tests make.
    parents: BTreeMap<String, Vec<String>>,
    files_read: Vec<String>,
    checks: Vec<Value>,
    tokens: Vec<String>,
    credentials: Vec<String>,
    trouble: VecDeque<Trouble>,
    broken: Vec<&'static str>,
}

/// The fake. It knows the App by its public key.
pub struct FakeGithub {
    public_key: Vec<u8>,
    clock: SharedClock,
    state: Mutex<State>,
}

type Answered = (StatusCode, HeaderMap, Vec<u8>);

fn ok(body: &Value) -> Answered {
    (StatusCode::OK, HeaderMap::new(), body.to_string().into_bytes())
}

fn refused(status: StatusCode) -> Answered {
    (status, HeaderMap::new(), br#"{"message":"refused"}"#.to_vec())
}

impl FakeGithub {
    /// A GitHub whose App has the key `pem`.
    ///
    /// # Panics
    /// If `pem` isn't an RSA key.
    pub fn new(pem: &str, clock: SharedClock) -> FakeGithub {
        FakeGithub { public_key: AppKey::parse(pem).expect("an RSA key").public(), clock, state: Mutex::default() }
    }

    /// The environment of a mek that is this App, with GitHub's API at `api`.
    pub fn env(pem: &str, api: &str) -> Vec<(&'static str, String)> {
        vec![
            ("MEK_GITHUB_API", api.to_owned()),
            ("MEK_GITHUB_APP_ID", APP_ID.to_string()),
            // As docs/hosting.md's command sends it.
            ("MEK_GITHUB_APP_KEY", base64::engine::general_purpose::STANDARD.encode(pem)),
            ("MEK_GITHUB_REPOSITORIES", REPOSITORY.to_owned()),
            ("MEK_GITHUB_WEBHOOK_SECRET", SECRET.to_owned()),
        ]
    }

    /// [`FakeGithub::env`], read.
    ///
    /// # Panics
    /// If `pem` isn't an RSA key or `api` no URL.
    pub fn settings(pem: &str, api: &str) -> Settings {
        let env = FakeGithub::env(pem, api);
        let get = |name: &str| env.iter().find(|(n, _)| *n == name).map(|(_, v)| v.clone());
        Settings::from_env(get).expect("good settings").expect("all settings")
    }

    /// Opens pull request `number`, or moves it: to the commit `head`, for the default branch, which is at
    /// `base` and which it left at `merge_base`.
    pub fn pull(&self, number: u64, head: &str, base: &str, merge_base: &str) {
        self.pull_into(DEFAULT_BRANCH, number, head, base, merge_base);
    }

    /// [`FakeGithub::pull`] for another branch.
    pub fn pull_into(&self, target: &str, number: u64, head: &str, base: &str, merge_base: &str) {
        let [target, head, base, merge_base] = [target, head, base, merge_base].map(str::to_owned);
        let pull = Pull { open: true, target, head, base, merge_base, merge: Merge::Pending, fork: false, labels: Vec::new() };
        lock(&self.state).pulls.insert(number, pull);
    }

    /// GitHub merges pull request `number` into its target as the commit `merge`, which has the files of `files`:
    /// a test gives it only those it reads.
    pub fn merge(&self, number: u64, merge: &str) {
        let mut state = lock(&self.state);
        let Some(pull) = state.pulls.get_mut(&number) else { return };
        pull.merge = Merge::Made(merge.to_owned());
        let parents = vec![pull.base.clone(), pull.head.clone()];
        state.parents.insert(merge.to_owned(), parents);
    }

    /// The pull request can't be merged into its target.
    pub fn conflict(&self, number: u64) {
        if let Some(pull) = lock(&self.state).pulls.get_mut(&number) {
            pull.merge = Merge::Conflict;
        }
    }

    /// The pull request's commits come from another repository.
    pub fn fork(&self, number: u64) {
        if let Some(pull) = lock(&self.state).pulls.get_mut(&number) {
            pull.fork = true;
        }
    }

    /// Gives a commit this file.
    pub fn file_at(&self, at: &str, path: &str, text: &str) {
        self.file_bytes_at(at, path, text.as_bytes());
    }

    /// Gives a commit this file, byte for byte: also what isn't text.
    pub fn file_bytes_at(&self, at: &str, path: &str, bytes: &[u8]) {
        lock(&self.state).files.insert((at.to_owned(), path.to_owned()), bytes.to_vec());
    }

    pub fn close(&self, number: u64) {
        if let Some(pull) = lock(&self.state).pulls.get_mut(&number) {
            pull.open = false;
        }
    }

    /// Gives a commit this `Cargo.lock`.
    pub fn lock_at(&self, at: &str, text: &str) {
        self.file_at(at, "Cargo.lock", text);
    }

    pub fn remove_lock(&self, at: &str) {
        lock(&self.state).files.remove(&(at.to_owned(), "Cargo.lock".to_owned()));
    }

    pub fn forget_checks(&self) {
        lock(&self.state).checks.clear();
    }

    pub fn trouble(&self, trouble: Trouble) {
        let mut state = lock(&self.state);
        match trouble {
            Trouble::Broken(path) => state.broken.push(path),
            trouble => state.trouble.push_back(trouble),
        }
    }

    /// Every check posted, oldest first, as it was sent.
    pub fn checks(&self) -> Vec<Value> {
        lock(&self.state).checks.clone()
    }

    /// Gives the pull request this label.
    pub fn label(&self, number: u64, name: &str) {
        if let Some(pull) = lock(&self.state).pulls.get_mut(&number) {
            pull.labels.push(name.to_owned());
        }
    }

    /// The commits whose `Cargo.lock` was read, in order.
    pub fn files_read(&self) -> Vec<String> {
        lock(&self.state).files_read.clone()
    }

    /// Every token the fake gave out or was shown: what must not be in a log.
    pub fn credentials(&self) -> Vec<String> {
        let state = lock(&self.state);
        state.tokens.iter().chain(&state.credentials).cloned().collect()
    }

    /// Whether `token` is one this App signed, is valid now, and lasts as briefly as GitHub demands.
    fn is_app(&self, token: &str) -> bool {
        let Some((signed, tag)) = token.rsplit_once('.') else { return false };
        let Ok(tag) = URL_SAFE_NO_PAD.decode(tag) else { return false };
        let key = signature::UnparsedPublicKey::new(&signature::RSA_PKCS1_2048_8192_SHA256, &self.public_key);
        let claims = signed.split_once('.').and_then(|(_, claims)| URL_SAFE_NO_PAD.decode(claims).ok()).unwrap_or_default();
        let claims: Value = serde_json::from_slice(&claims).unwrap_or_default();
        let time = |name: &str| claims[name].as_u64().unwrap_or_default();
        let now = self.clock.unix().as_secs();
        key.verify(signed.as_bytes(), &tag).is_ok()
            && claims["iss"].as_str().and_then(|id| id.parse().ok()) == Some(APP_ID)
            && time("iat") <= now
            && now < time("exp")
            && time("exp").saturating_sub(time("iat")) <= 600
    }

    /// Answers a request, or doesn't. `path` has the query.
    pub fn answer(&self, method: &Method, path: &str, headers: &HeaderMap, body: &[u8]) -> Option<Answered> {
        let bearer = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
        let bearer = bearer.unwrap_or_default().to_owned();
        let mut state = lock(&self.state);
        state.credentials.push(bearer.clone());
        if state.broken.iter().any(|start| path.starts_with(start)) {
            return Some(refused(StatusCode::INTERNAL_SERVER_ERROR));
        }
        let refusal = match state.trouble.front() {
            Some(Trouble::Status(status)) => Some((*status, HeaderMap::new())),
            Some(Trouble::Limited(status, headers)) => {
                Some((*status, headers.iter().map(|(n, v)| (HeaderName::from_static(n), HeaderValue::from(*v))).collect()))
            }
            _ => None,
        };
        if let Some((status, headers)) = refusal {
            state.trouble.pop_front();
            return Some((StatusCode::from_u16(status).unwrap_or_default(), headers, b"{}".to_vec()));
        }
        let body: Value = serde_json::from_slice(body).unwrap_or_default();
        let answer = if path == format!("/app/installations/{INSTALLATION}/access_tokens") && *method == Method::POST {
            if self.is_app(&bearer) { state.token(&body) } else { refused(StatusCode::UNAUTHORIZED) }
        } else if !state.tokens.contains(&bearer) {
            refused(StatusCode::UNAUTHORIZED)
        } else if let Some(rest) = path.strip_prefix(&format!("/repos/{REPOSITORY}")) {
            state.repository(method, rest, headers, body)
        } else {
            refused(StatusCode::NOT_FOUND)
        };
        if let Some(Trouble::LostAfter(request)) = state.trouble.front()
            && *request == format!("{method} {path}")
        {
            state.trouble.pop_front();
            return None;
        }
        Some(answer)
    }
}

impl State {
    fn token(&mut self, body: &Value) -> Answered {
        let permissions: BTreeMap<_, _> = PERMISSIONS.iter().copied().collect();
        let name = REPOSITORY.split_once('/').map(|(_, name)| name);
        if body["repositories"] != json!([name]) || body["permissions"] != json!(permissions) {
            return refused(StatusCode::UNPROCESSABLE_ENTITY);
        }
        let token = format!("ghs_FakeInstallationToken{:04}", self.tokens.len());
        self.tokens.push(token.clone());
        if matches!(self.trouble.front(), Some(Trouble::TokenAsText)) {
            self.trouble.pop_front();
            return ok(&json!(token));
        }
        ok(&json!({"token": token, "expires_at": "2099-01-01T00:00:00Z"}))
    }

    fn repository(&mut self, method: &Method, path: &str, headers: &HeaderMap, body: Value) -> Answered {
        let missing = || refused(StatusCode::NOT_FOUND);
        if *method == Method::POST && path == "/check-runs" {
            if matches!(self.trouble.front(), Some(Trouble::Overtaken(_)))
                && let Some(Trouble::Overtaken(first)) = self.trouble.pop_front()
            {
                self.checks.push(first);
            }
            self.checks.push(body);
            return (StatusCode::CREATED, HeaderMap::new(), b"{}".to_vec());
        }
        if let Some(number) = path.strip_prefix("/pulls/") {
            let Some(pull) = number.parse().ok().and_then(|n: u64| self.pulls.get(&n)) else { return missing() };
            let state = if pull.open { "open" } else { "closed" };
            let repo = json!({"default_branch": DEFAULT_BRANCH, "full_name": REPOSITORY, "id": REPOSITORY_ID});
            let base = json!({"ref": pull.target, "sha": pull.base, "repo": repo});
            let from = if pull.fork { "someone/repo" } else { REPOSITORY };
            let head = json!({"sha": pull.head, "repo": {"full_name": from}});
            let labels: Vec<Value> = pull.labels.iter().map(|name| json!({"name": name})).collect();
            let (merge, mergeable) = match &pull.merge {
                Merge::Pending => (Value::Null, Value::Null),
                Merge::Conflict => (Value::Null, json!(false)),
                Merge::Made(merge) => (json!(merge), json!(true)),
            };
            return ok(&json!({
                "state": state,
                "head": head,
                "base": base,
                "merge_commit_sha": merge,
                "mergeable": mergeable,
                "labels": labels,
            }));
        }
        if let Some(at) = path.strip_prefix("/git/commits/") {
            return self.parents.get(at).map_or_else(missing, |parents| {
                let parents: Vec<Value> = parents.iter().map(|sha| json!({"sha": sha})).collect();
                ok(&json!({"sha": at, "parents": parents}))
            });
        }
        if let Some(range) = path.strip_prefix("/compare/").and_then(|p| p.strip_suffix("?per_page=1&page=2")) {
            let pull = self.pulls.values().find(|p| range == format!("{}...{}", p.base, p.head));
            return pull.map_or_else(missing, |p| ok(&json!({"merge_base_commit": {"sha": p.merge_base}})));
        }
        if let Some((file, at)) = path.strip_prefix("/contents/").and_then(|p| p.split_once("?ref=")) {
            if file == "Cargo.lock" {
                self.files_read.push(at.to_owned());
            }
            let raw = headers.get(header::ACCEPT).is_some_and(|v| v == "application/vnd.github.raw+json");
            let bytes = self.files.get(&(at.to_owned(), file.to_owned())).filter(|_| raw);
            return bytes.map_or_else(missing, |bytes| (StatusCode::OK, HeaderMap::new(), bytes.clone()));
        }
        let listed = path.strip_prefix("/commits/").and_then(|p| p.strip_suffix("&per_page=100"));
        let listed = listed.and_then(|p| p.split_once(&format!("/check-runs?app_id={APP_ID}&filter=")));
        // `latest` is the latest check of each name.
        let Some((at, latest)) =
            listed.and_then(|(at, filter)| Some((at, *[("latest", true), ("all", false)].iter().find(|f| f.0 == filter)?)))
        else {
            return missing();
        };
        let mut names = Vec::new();
        let mut newest = |c: &&Value| {
            !latest.1
                || (!names.contains(&c["name"]) && {
                    names.push(c["name"].clone());
                    true
                })
        };
        let runs: Vec<_> = self.checks.iter().rev().filter(|c| c["head_sha"] == at).filter(|c| newest(c)).take(100).collect();
        ok(&json!({"total_count": runs.len(), "check_runs": runs}))
    }
}

impl Http for FakeGithub {
    fn send<'a>(
        &'a self,
        method: Method,
        url: &'a str,
        headers: &'a [(HeaderName, HeaderValue)],
        body: Option<Bytes>,
    ) -> Pin<Box<dyn Future<Output = Result<Response, mek_client::Error>> + Send + 'a>> {
        let headers: HeaderMap = headers.iter().cloned().collect();
        let path = url.strip_prefix("https://api.github.com").unwrap_or_default();
        let answer = self.answer(&method, path, &headers, &body.unwrap_or_default());
        Box::pin(std::future::ready(match answer {
            None => Err(mek_client::Error::Timeout(std::time::Duration::from_secs(20))),
            Some((_, _, body)) if body.len() > MAX_ANSWER => Err(mek_client::Error::TooLarge(MAX_ANSWER)),
            Some((status, headers, body)) => Ok(Response { status, version: http::Version::HTTP_11, headers, body: Bytes::from(body) }),
        }))
    }
}

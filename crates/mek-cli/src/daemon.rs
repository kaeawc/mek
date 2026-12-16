//! The `mek daemon` client: watch a git worktree and send each tracked change to mek as content
//! hashes, then only the files the server lacks, then the change manifest (slice 1 of #44/#45;
//! docs/cli.md, "Before the push").
//!
//! The scan is pure git + filesystem: only tracked files that differ from `HEAD` are read, and
//! untracked and ignored files are never read, sent or named — only their counts. The manifest is the
//! same canonical JSON the server records ([`canonical_manifest`]); its SHA-256 is what makes a replay
//! (the same manifest sent again) free. The transport and the sleeper are injected, so tests drive time
//! with a fake clock and the network with a fake transport.

use crate::backend::BoxFut;
use crate::error::Error;
use crate::wait::Sleep;
use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{HeaderName, HeaderValue, Method};
use mek_client::{ClientOptions, HttpClient};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The largest file a blob may be, matching `mek-server`'s `unpushed::MAX_BLOB`: 4 MiB. A tracked file
/// over this is left out with a reason, not uploaded.
pub const MAX_BLOB: usize = 4 << 20;

/// What a change does to one path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Upsert,
    Delete,
}

impl Action {
    fn as_str(self) -> &'static str {
        match self {
            Action::Upsert => "upsert",
            Action::Delete => "delete",
        }
    }
}

/// One tracked change, with the content of an upsert (already hashed) ready to upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub path: String,
    pub action: Action,
    pub mode: Option<&'static str>,
    pub sha256: Option<String>,
    /// The file's bytes, or a symlink's target bytes; only for an upsert.
    pub content: Option<Vec<u8>>,
}

/// A tracked file left out, and why (never its content).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skipped {
    pub path: String,
    pub reason: String,
}

/// What the scan found: every tracked change against `HEAD`, and only the counts of what it left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scan {
    pub base: String,
    /// The branch, or `HEAD` when detached.
    pub reference: String,
    /// Sorted by path.
    pub files: Vec<File>,
    pub skipped: Vec<Skipped>,
    pub untracked: usize,
    pub ignored: usize,
}

/// SHA-256 of `data`.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    out.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, data).as_ref());
    out
}

/// Lowercase hex of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether `url` is a server mek may send a token to: `https://` anywhere, or plain `http://` only to a
/// loopback host. Returns the URL without a trailing slash.
pub fn server_url(url: &str) -> Result<String, Error> {
    let uri: http::Uri = url.parse().map_err(|_| Error::Usage(format!("--server isn't a URL: {url}")))?;
    let host = uri.host().unwrap_or_default();
    let loopback = matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]");
    let ok = uri.scheme_str() == Some("https") || (uri.scheme_str() == Some("http") && loopback);
    if !ok {
        return Err(Error::Usage("the server must be https:// unless its host is loopback".into()));
    }
    Ok(url.trim_end_matches('/').to_owned())
}

/// The canonical manifest JSON, matching `mek-server`'s `unpushed::Manifest` (sorted paths, stable field
/// names; the slice-2 contract). `files` and `skipped` are sorted here, so the server and client hash
/// the same bytes.
pub fn canonical_manifest(repository: &str, base: &str, reference: &str, worktree: &str, files: &[File], skipped: &[Skipped]) -> Value {
    let mut files: Vec<&File> = files.iter().collect();
    files.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| action_order(a.action).cmp(&action_order(b.action))));
    let mut skipped: Vec<&Skipped> = skipped.iter().collect();
    skipped.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.reason.cmp(&b.reason)));
    let files = files.iter().map(|f| json!({"path": f.path, "action": f.action.as_str(), "mode": f.mode, "sha256": f.sha256}));
    let skipped = skipped.iter().map(|s| json!({"path": s.path, "reason": s.reason}));
    json!({
        "version": 1,
        "repository": repository,
        "base": base,
        "ref": reference,
        "worktree": worktree,
        "files": files.collect::<Vec<_>>(),
        "skipped": skipped.collect::<Vec<_>>(),
    })
}

fn action_order(action: Action) -> u8 {
    match action {
        Action::Delete => 0,
        Action::Upsert => 1,
    }
}

/// Sends the three daemon requests. The real one is [`HttpTransport`]; tests use a fake.
pub trait Transport: Send + Sync {
    fn missing<'a>(&'a self, server: &'a str, hashes: &'a [String], token: &'a str) -> BoxFut<'a, Result<Vec<String>, Error>>;
    fn put_blob<'a>(&'a self, server: &'a str, hash: &'a str, bytes: &'a [u8], token: &'a str) -> BoxFut<'a, Result<(), Error>>;
    fn change<'a>(&'a self, server: &'a str, manifest: &'a Value, token: &'a str) -> BoxFut<'a, Result<(), Error>>;
}

/// The transport over [`HttpClient`], with the bearer token in the `Authorization` header (and never in
/// a log: the client keeps headers out of its `Debug`).
pub struct HttpTransport {
    http: HttpClient,
}

impl HttpTransport {
    pub fn new() -> Result<HttpTransport, Error> {
        Ok(HttpTransport { http: HttpClient::new(ClientOptions::default()).map_err(|e| Error::Usage(e.to_string()))? })
    }

    fn headers(token: &str) -> Vec<(HeaderName, HeaderValue)> {
        let mut auth = HeaderValue::try_from(format!("Bearer {token}")).unwrap_or_else(|_| HeaderValue::from_static("Bearer"));
        auth.set_sensitive(true);
        vec![(AUTHORIZATION, auth)]
    }
}

impl Transport for HttpTransport {
    fn missing<'a>(&'a self, server: &'a str, hashes: &'a [String], token: &'a str) -> BoxFut<'a, Result<Vec<String>, Error>> {
        Box::pin(async move {
            #[derive(Deserialize)]
            struct Answer {
                missing: Vec<String>,
            }
            let body = serde_json::to_vec(&json!({"hashes": hashes})).map_err(|e| Error::Usage(e.to_string()))?;
            let mut headers = Self::headers(token);
            headers.push((CONTENT_TYPE, HeaderValue::from_static("application/json")));
            let answer = self
                .http
                .send(Method::POST, &format!("{server}/daemon/blobs/missing"), &headers, Some(body.into()))
                .await
                .map_err(|e| Error::Unreachable { what: "asking for missing blobs", host: server.to_owned(), why: e.to_string() })?;
            if !answer.status.is_success() {
                return Err(Error::Status { what: "asking for missing blobs", host: server.to_owned(), status: answer.status.as_u16() });
            }
            let answer: Answer = serde_json::from_slice(&answer.body)
                .map_err(|_| Error::Answer { what: "the missing-blob answer", host: server.to_owned() })?;
            Ok(answer.missing)
        })
    }

    fn put_blob<'a>(&'a self, server: &'a str, hash: &'a str, bytes: &'a [u8], token: &'a str) -> BoxFut<'a, Result<(), Error>> {
        Box::pin(async move {
            let answer = self
                .http
                .send(Method::POST, &format!("{server}/daemon/blobs/{hash}"), &Self::headers(token), Some(bytes.to_vec().into()))
                .await
                .map_err(|e| Error::Unreachable { what: "uploading a blob", host: server.to_owned(), why: e.to_string() })?;
            if answer.status.is_success() {
                Ok(())
            } else {
                Err(Error::Status { what: "uploading a blob", host: server.to_owned(), status: answer.status.as_u16() })
            }
        })
    }

    fn change<'a>(&'a self, server: &'a str, manifest: &'a Value, token: &'a str) -> BoxFut<'a, Result<(), Error>> {
        Box::pin(async move {
            let body = serde_json::to_vec(manifest).map_err(|e| Error::Usage(e.to_string()))?;
            let mut headers = Self::headers(token);
            headers.push((CONTENT_TYPE, HeaderValue::from_static("application/json")));
            let answer = self
                .http
                .send(Method::POST, &format!("{server}/daemon/changes"), &headers, Some(body.into()))
                .await
                .map_err(|e| Error::Unreachable { what: "recording the change", host: server.to_owned(), why: e.to_string() })?;
            if answer.status.is_success() {
                Ok(())
            } else {
                Err(Error::Status { what: "recording the change", host: server.to_owned(), status: answer.status.as_u16() })
            }
        })
    }
}

/// Runs `git args` in `worktree`, returning its stdout. A failure is an error naming the command, never
/// a path a stranger chose.
#[expect(
    clippy::disallowed_methods,
    reason = "git is the only way to read a worktree's tracked changes; each daemon step runs a few, not one per request"
)]
fn git(worktree: &Path, args: &[&str]) -> Result<Vec<u8>, Error> {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(worktree)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| Error::Usage(format!("running git: {e}")))?;
    if !out.status.success() {
        return Err(Error::Usage(format!("git {} failed", args.join(" "))));
    }
    Ok(out.stdout)
}

fn git_text(worktree: &Path, args: &[&str]) -> Result<String, Error> {
    let out = git(worktree, args)?;
    Ok(String::from_utf8_lossy(&out).trim().to_owned())
}

/// Counts the NUL-separated entries in `out`.
fn count_entries(out: &[u8]) -> usize {
    out.split(|b| *b == 0).filter(|part| !part.is_empty()).count()
}

/// The stable worktree id: SHA-256 hex of the canonical path, so the path itself never leaves the
/// machine.
pub fn worktree_id(worktree: &Path) -> Result<String, Error> {
    let canonical = std::fs::canonicalize(worktree).map_err(|e| Error::Usage(format!("the worktree isn't readable: {e}")))?;
    Ok(hex(&sha256(canonical.as_os_str().as_encoded_bytes())))
}

/// The repository as `owner/name`, from the git remote: `upstream`, else `origin`, else the only one.
pub fn remote_repo(worktree: &Path) -> Result<String, Error> {
    let remotes = git_text(worktree, &["remote"])?;
    let names: Vec<&str> = remotes.lines().collect();
    let pick = names
        .iter()
        .find(|n| **n == "upstream")
        .or_else(|| names.iter().find(|n| **n == "origin"))
        .copied()
        .or_else(|| (names.len() == 1).then(|| names[0]));
    let Some(name) = pick else {
        return Err(Error::Usage("no git remote, and --repo wasn't given; set --repo OWNER/NAME".into()));
    };
    let url = git_text(worktree, &["remote", "get-url", name])?;
    repo_from_url(&url).ok_or_else(|| Error::Usage(format!("the remote's URL isn't OWNER/NAME: {url}")))
}

/// Reads `owner/name` from a remote URL, in any form git takes.
fn repo_from_url(url: &str) -> Option<String> {
    let path = if let Some((_, rest)) = url.split_once("://") {
        rest.split_once('/').map(|(_, path)| path)?
    } else {
        // git@host:owner/name.git
        url.split_once(':')?.1
    };
    let path = path.trim_start_matches('/').trim_end_matches('/').strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.rsplit_once('/')?;
    if owner.is_empty() || name.is_empty() || owner.contains('/') {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

/// Scans `worktree`: the tracked changes against `HEAD`, and only the counts of what is left out.
pub fn scan(worktree: &Path) -> Result<Scan, Error> {
    let base = git_text(worktree, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    if base.len() != 40 || !base.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(Error::Usage(format!("HEAD is not a 40-digit commit id: {base}")));
    }
    // The daemon also verifies the base is a commit in the repository.
    let _ = git(worktree, &["cat-file", "-e", &format!("{base}^{{commit}}")])?;
    let reference = {
        let branch = git_text(worktree, &["symbolic-ref", "--quiet", "--short", "HEAD"])?;
        if branch.is_empty() { "HEAD".to_owned() } else { branch }
    };

    // Only tracked changes against HEAD; renames come as delete(old) + upsert(new).
    let diff = git(worktree, &["diff", "--name-status", "-z", "--find-renames", "HEAD"])?;
    let mut files = Vec::new();
    let mut skipped = Vec::new();
    let mut parts = diff.split(|b| *b == 0);
    while let Some(status) = parts.next() {
        if status.is_empty() {
            break;
        }
        let status = String::from_utf8_lossy(status).into_owned();
        if status.starts_with('R') || status.starts_with('C') {
            let (Some(old), Some(new)) = (parts.next(), parts.next()) else { break };
            files.push(File { path: lossy(old), action: Action::Delete, mode: None, sha256: None, content: None });
            push_upsert(worktree, &lossy(new), &mut files, &mut skipped);
        } else {
            let Some(path) = parts.next() else { break };
            match status.chars().next() {
                Some('D') => files.push(File { path: lossy(path), action: Action::Delete, mode: None, sha256: None, content: None }),
                _ => push_upsert(worktree, &lossy(path), &mut files, &mut skipped),
            }
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| action_order(a.action).cmp(&action_order(b.action))));
    skipped.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.reason.cmp(&b.reason)));

    let untracked = count_entries(&git(worktree, &["ls-files", "--others", "--exclude-standard", "-z"])?);
    let ignored = count_entries(&git(worktree, &["ls-files", "--others", "--ignored", "--exclude-standard", "-z"])?);

    Ok(Scan { base, reference, files, skipped, untracked, ignored })
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Reads a tracked file's content and mode into an upsert, or records it as skipped with a reason.
fn push_upsert(worktree: &Path, path: &str, files: &mut Vec<File>, skipped: &mut Vec<Skipped>) {
    let full = worktree.join(path);
    let meta = match std::fs::symlink_metadata(&full) {
        Ok(meta) => meta,
        Err(e) => {
            skipped.push(Skipped { path: path.to_owned(), reason: format!("unreadable: {e}") });
            return;
        }
    };
    if meta.file_type().is_symlink() {
        match std::fs::read_link(&full) {
            Ok(target) => {
                let content = target.as_os_str().as_encoded_bytes().to_vec();
                files.push(File {
                    path: path.to_owned(),
                    action: Action::Upsert,
                    mode: Some("120000"),
                    sha256: Some(hex(&sha256(&content))),
                    content: Some(content),
                });
            }
            Err(e) => skipped.push(Skipped { path: path.to_owned(), reason: format!("unreadable: {e}") }),
        }
        return;
    }
    if !meta.is_file() {
        skipped.push(Skipped { path: path.to_owned(), reason: "not a regular file (a directory or submodule)".into() });
        return;
    }
    // Check the size before reading, so a huge tracked file is skipped without being loaded whole.
    if meta.len() > u64::try_from(MAX_BLOB).unwrap_or(u64::MAX) {
        skipped.push(Skipped { path: path.to_owned(), reason: "over 4 MiB".into() });
        return;
    }
    match std::fs::read(&full) {
        Ok(content) if content.len() > MAX_BLOB => skipped.push(Skipped { path: path.to_owned(), reason: "over 4 MiB".into() }),
        Ok(content) => {
            let mode = if is_executable(&meta) { "100755" } else { "100644" };
            files.push(File {
                path: path.to_owned(),
                action: Action::Upsert,
                mode: Some(mode),
                sha256: Some(hex(&sha256(&content))),
                content: Some(content),
            });
        }
        Err(e) => skipped.push(Skipped { path: path.to_owned(), reason: format!("unreadable: {e}") }),
    }
}

#[cfg(unix)]
fn is_executable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_: &std::fs::Metadata) -> bool {
    false
}

/// The daemon: scans `worktree` on each poll and sends each new manifest, hashes first, then only the
/// blobs the server lacks. The sleeper is injected so tests drive time without waiting.
pub struct Daemon {
    pub transport: Arc<dyn Transport>,
    pub server: String,
    pub token: String,
    pub repository: String,
    pub worktree: PathBuf,
    pub worktree_id: String,
    pub poll: Duration,
    pub once: bool,
    pub sleeper: Arc<dyn Sleep>,
}

impl Daemon {
    /// The canonical manifest for `scan`, and its SHA-256 (the replay key).
    pub fn manifest(&self, scan: &Scan) -> (Value, [u8; 32]) {
        let manifest = canonical_manifest(&self.repository, &scan.base, &scan.reference, &self.worktree_id, &scan.files, &scan.skipped);
        let hash = sha256(&serde_json::to_vec(&manifest).expect("a JSON value serializes"));
        (manifest, hash)
    }

    /// Sends one scan: announce the hashes, upload only the missing blobs, then record the manifest.
    pub async fn send(&self, scan: &Scan, manifest: &Value) -> Result<(), Error> {
        let upserts: Vec<(&File, &str)> =
            scan.files.iter().filter(|f| f.action == Action::Upsert).map(|f| (f, f.sha256.as_deref().unwrap_or_default())).collect();
        let hashes: Vec<String> = upserts.iter().map(|(_, hash)| (*hash).to_owned()).collect();
        let missing = self.transport.missing(&self.server, &hashes, &self.token).await?;
        let missing: BTreeSet<&str> = missing.iter().map(String::as_str).collect();
        for (file, hash) in &upserts {
            if missing.contains(hash) {
                let content = file.content.as_deref().unwrap_or_default();
                self.transport.put_blob(&self.server, hash, content, &self.token).await?;
            }
        }
        self.transport.change(&self.server, manifest, &self.token).await?;
        Ok(())
    }

    /// Scans once and, if the manifest has changed since `last`, sends it. Returns whether it sent, and
    /// the scan (for the caller's counts).
    pub async fn step(&self, last: &mut Option<[u8; 32]>) -> Result<(bool, Scan), Error> {
        let scan = scan(&self.worktree)?;
        let (manifest, hash) = self.manifest(&scan);
        if *last == Some(hash) {
            return Ok((false, scan));
        }
        self.send(&scan, &manifest).await?;
        *last = Some(hash);
        Ok((true, scan))
    }

    /// Scans and sends until `--once`, or forever: a manifest that hasn't changed isn't sent again.
    pub async fn run(&self) -> Result<(), Error> {
        let mut last: Option<[u8; 32]> = None;
        loop {
            let (sent, scan) = self.step(&mut last).await?;
            if sent {
                eprintln!(
                    "sent {} change: {} files, {} skipped; {} untracked and {} ignored left out",
                    self.repository,
                    scan.files.len(),
                    scan.skipped.len(),
                    scan.untracked,
                    scan.ignored,
                );
            }
            if self.once {
                break;
            }
            self.sleeper.sleep_for(self.poll).await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mek_core::clock::lock;
    use mek_core::retry::Instant;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// A transport that records what was sent and answers `missing` from a script.
    #[derive(Default)]
    struct Fake {
        missing: Mutex<VecDeque<Vec<String>>>,
        missing_asked: Mutex<Vec<Vec<String>>>,
        put_blobs: Mutex<Vec<(String, Vec<u8>)>>,
        changes: Mutex<Vec<Value>>,
    }

    impl Fake {
        fn missing_answer(&self, answer: Vec<String>) -> &Self {
            lock(&self.missing).push_back(answer);
            self
        }
    }

    impl Transport for Fake {
        fn missing<'a>(&'a self, _server: &'a str, hashes: &'a [String], _token: &'a str) -> BoxFut<'a, Result<Vec<String>, Error>> {
            let answer = lock(&self.missing).pop_front().unwrap_or_else(|| hashes.to_vec());
            lock(&self.missing_asked).push(hashes.to_vec());
            Box::pin(async move { Ok(answer) })
        }

        fn put_blob<'a>(&'a self, _server: &'a str, hash: &'a str, bytes: &'a [u8], _token: &'a str) -> BoxFut<'a, Result<(), Error>> {
            lock(&self.put_blobs).push((hash.to_owned(), bytes.to_vec()));
            Box::pin(async move { Ok(()) })
        }

        fn change<'a>(&'a self, _server: &'a str, manifest: &'a Value, _token: &'a str) -> BoxFut<'a, Result<(), Error>> {
            lock(&self.changes).push(manifest.clone());
            Box::pin(async move { Ok(()) })
        }
    }

    /// A git repository in a scratch directory, with an initial commit of `files`.
    fn repo(tag: &str, files: &[(&str, &str)]) -> mek_testkit::Scratch {
        let s = mek_testkit::Scratch::new(tag);
        git(&s, &["init", "-q"]);
        git(&s, &["config", "user.email", "t@example.com"]);
        git(&s, &["config", "user.name", "t"]);
        git(&s, &["config", "commit.gpgsign", "false"]);
        git(&s, &["remote", "add", "origin", "https://github.com/o/r.git"]);
        for (name, content) in files {
            std::fs::write(s.join(name), content).expect("write");
        }
        git(&s, &["add", "."]);
        git(&s, &["commit", "-q", "-m", "initial"]);
        s
    }

    fn git(scratch: &std::path::Path, args: &[&str]) -> String {
        #[expect(clippy::disallowed_methods, reason = "the tests build scratch git repositories to scan")]
        let out = std::process::Command::new("git").args(args).current_dir(scratch).output().expect("git");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn daemon(scratch: &std::path::Path, transport: Arc<Fake>) -> Daemon {
        Daemon {
            transport,
            server: "https://mek.fly.dev".into(),
            token: "secret".into(),
            repository: "o/r".into(),
            worktree: scratch.to_path_buf(),
            worktree_id: "a".repeat(64),
            poll: Duration::from_millis(250),
            once: false,
            sleeper: Arc::new(Instant::default()),
        }
    }

    fn actions(files: &[File]) -> Vec<(&str, &str)> {
        files.iter().map(|f| (f.path.as_str(), if f.action == Action::Upsert { "upsert" } else { "delete" })).collect()
    }

    #[test]
    fn scan_reports_modified_added_deleted_and_renamed() {
        let s = repo("scan-kinds", &[("a", "a1"), ("b", "b1"), ("d", "d1")]);
        std::fs::write(s.join("a"), "a2").expect("modify a");
        std::fs::write(s.join("c"), "c1").expect("new c");
        git(&s, &["add", "c"]);
        std::fs::remove_file(s.join("b")).expect("delete b");
        git(&s, &["add", "b"]);
        git(&s, &["mv", "d", "e"]);

        let scan = scan(&s).expect("scan");
        let mut got = actions(&scan.files);
        got.sort_unstable();
        assert_eq!(got, [("a", "upsert"), ("b", "delete"), ("c", "upsert"), ("d", "delete"), ("e", "upsert")]);
    }

    #[cfg(unix)]
    #[test]
    fn scan_hashes_exec_bit_and_symlink_target() {
        use std::os::unix::fs::PermissionsExt as _;
        let s = repo("scan-modes", &[("x", "x1")]);
        std::fs::write(s.join("x"), "x2").expect("modify x");
        let mut perms = std::fs::metadata(s.join("x")).expect("meta").permissions();
        perms.set_mode(0o100_755);
        std::fs::set_permissions(s.join("x"), perms).expect("chmod");
        std::os::unix::fs::symlink("target.txt", s.join("l")).expect("symlink");
        git(&s, &["add", "l"]);

        let scan = scan(&s).expect("scan");
        let exec = scan.files.iter().find(|f| f.path == "x").expect("x is there");
        assert_eq!(exec.mode, Some("100755"));
        let link = scan.files.iter().find(|f| f.path == "l").expect("l is there");
        assert_eq!(link.mode, Some("120000"));
        assert_eq!(link.content.as_deref(), Some(&b"target.txt"[..]));
        let target_hash = hex(&sha256(b"target.txt"));
        assert_eq!(link.sha256.as_deref(), Some(target_hash.as_str()));
    }

    #[test]
    fn a_tracked_file_over_the_cap_is_skipped_not_uploaded() {
        let s = repo("scan-large", &[("a", "a1")]);
        let big = vec![b'x'; MAX_BLOB + 1];
        std::fs::write(s.join("big"), &big).expect("big file");
        git(&s, &["add", "big"]);

        let scan = scan(&s).expect("scan");
        assert!(scan.files.iter().all(|f| f.path != "big"), "the big file isn't a blob");
        assert!(scan.skipped.iter().any(|k| k.path == "big" && k.reason.contains("4 MiB")), "{:?}", scan.skipped);
    }

    #[test]
    fn untracked_and_ignored_are_counted_and_never_named() {
        let s = repo("scan-private", &[(".gitignore", "ignored.txt\n"), ("a", "a1")]);
        std::fs::write(s.join("ignored.txt"), "ignored secret").expect("ignored");
        std::fs::write(s.join("secret.txt"), "untracked secret").expect("untracked");

        let scan = scan(&s).expect("scan");
        assert_eq!((scan.untracked, scan.ignored), (1, 1));
        let manifest = canonical_manifest("o/r", &scan.base, &scan.reference, &"a".repeat(64), &scan.files, &scan.skipped);
        let text = manifest.to_string();
        assert!(!text.contains("secret.txt") && !text.contains("untracked secret"), "untracked content/name leaked: {text}");
        assert!(!text.contains("ignored.txt") && !text.contains("ignored secret"), "ignored content/name leaked: {text}");
        assert!(scan.files.is_empty(), "no tracked change");
    }

    #[test]
    fn a_head_that_isnt_a_commit_is_an_error() {
        let s = mek_testkit::Scratch::new("scan-no-commit");
        git(&s, &["init", "-q"]);
        let error = scan(&s).expect_err("no commit");
        assert!(error.to_string().contains("git"), "{error}");
    }

    #[test]
    fn the_server_must_be_https_unless_loopback() {
        for good in ["https://mek.fly.dev", "http://localhost:8080", "http://127.0.0.1:8080", "http://[::1]:8080"] {
            assert!(server_url(good).is_ok(), "{good}");
        }
        for bad in ["http://mek.fly.dev", "ftp://localhost", "mek.fly.dev"] {
            assert!(server_url(bad).is_err(), "{bad}");
        }
        assert_eq!(server_url("https://mek.fly.dev/").expect("url"), "https://mek.fly.dev");
    }

    #[test]
    fn the_repository_comes_from_the_remote() {
        let s = repo("scan-remote", &[("a", "a1")]);
        assert_eq!(remote_repo(&s).expect("repo"), "o/r");
        git(&s, &["remote", "add", "upstream", "https://github.com/up/repo.git"]);
        assert_eq!(remote_repo(&s).expect("repo"), "up/repo", "upstream wins");
        git(&s, &["remote", "remove", "upstream"]);
        git(&s, &["remote", "remove", "origin"]);
        assert!(remote_repo(&s).is_err(), "no remote");
    }

    #[tokio::test]
    async fn only_the_missing_blobs_are_uploaded_and_then_the_manifest() {
        let s = repo("send", &[("a", "a1"), ("b", "b1")]);
        std::fs::write(s.join("a"), "a2").expect("modify a");
        std::fs::write(s.join("b"), "b2").expect("modify b");
        let scan = scan(&s).expect("scan");
        let transport = Arc::new(Fake::default());
        // Only a's hash is missing on the server; b is already there.
        let a_hash = scan.files.iter().find(|f| f.path == "a").expect("a").sha256.clone().expect("hash");
        transport.missing_answer(vec![a_hash.clone()]);
        let d = daemon(&s, transport.clone());
        let (manifest, _) = d.manifest(&scan);
        d.send(&scan, &manifest).await.expect("send");

        let put = lock(&transport.put_blobs).clone();
        assert_eq!(put.len(), 1, "only the missing blob is uploaded");
        assert_eq!(put[0].0, a_hash);
        assert_eq!(lock(&transport.changes).len(), 1, "the manifest is recorded last");
        assert_eq!(lock(&transport.missing_asked).len(), 1);
    }

    #[tokio::test]
    async fn an_unchanged_manifest_is_not_sent_again() {
        let s = repo("replay", &[("a", "a1")]);
        std::fs::write(s.join("a"), "a2").expect("modify a");
        let transport = Arc::new(Fake::default());
        let d = daemon(&s, transport.clone());
        let mut last = None;
        assert!(d.step(&mut last).await.expect("step").0, "the first scan sends");
        assert!(!d.step(&mut last).await.expect("step").0, "the same manifest isn't sent again");
        assert_eq!(lock(&transport.changes).len(), 1);
        // An edit changes the content, so it sends again.
        std::fs::write(s.join("a"), "a3").expect("edit again");
        assert!(d.step(&mut last).await.expect("step").0, "a content change sends a new manifest");
        assert_eq!(lock(&transport.changes).len(), 2);
    }
}

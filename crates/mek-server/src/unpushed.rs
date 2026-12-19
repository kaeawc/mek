//! Content-addressed blobs and the unpushed-change manifests a local `mek daemon` sends, as the first
//! slice of #44/#45 (docs/design.md, "Work that isn't pushed"): a daemon watches a worktree and sends
//! each tracked change as content hashes plus only the files the server lacks; the server authenticates
//! it, stores the blobs, and records the change manifest. Running a pipeline on those files is slice 2.
//!
//! - A **blob** is one file's content, addressed by its SHA-256. The same content in two repositories is
//!   one blob, so quota and pruning count each byte once.
//! - A **change** is one manifest: the repository, the base commit, the worktree's identity and ref, and
//!   the files that differ from the base. [`Manifest::parse`] turns the wire JSON into a canonical form
//!   (sorted paths, stable field names), which is the slice-2 contract: a later push is matched by base
//!   commit + blob hashes.
//! - A record is idempotent by `(repository, manifest_hash)`: sending the same manifest again returns the
//!   same id and adds no row.
//! - Growth is bounded per repository (a change-count cap and a byte quota over the blobs its changes
//!   reference) and by retention: an authenticated write prunes changes older than [`RETENTION`] and the
//!   blobs they leave unreferenced. Nothing asks the store on a timer while idle.
//!
//! [`MemUnpushed`] is the store for tests and for a server without a database; [`PgUnpushed`] (feature
//! `postgres`) is the real one, over `mek-db`'s pool. Both implement the same [`Unpushed`] contract.

use mek_core::cache::BoxFut;
use ring::digest::SHA256;
use serde_json::Value;
use std::time::Duration;

mod mem;
#[cfg(feature = "postgres")]
mod pg;

pub use mem::MemUnpushed;
#[cfg(feature = "postgres")]
pub use pg::PgUnpushed;

pub type ChangeId = i64;

/// The largest blob accepted, and the largest single request body: 4 MiB.
pub const MAX_BLOB: usize = 4 << 20;

/// A repository's referenced blobs are capped at 64 MiB in total.
pub const MAX_BLOB_BYTES_PER_REPO: u64 = 64 << 20;

/// Every blob stored, referenced or not, is capped at 256 MiB: an upload never recorded by a change
/// (or many repositories' changes together) can't grow the store without bound.
pub const MAX_BLOB_BYTES_TOTAL: u64 = 256 << 20;

/// A repository keeps at most this many changes.
pub const MAX_CHANGES_PER_REPO: usize = 1000;

/// Changes older than this, and the blobs they leave unreferenced, are pruned on an authenticated write.
pub const RETENTION: Duration = Duration::from_hours(24);

/// The most files one change may name, and the most hashes one `missing` request may ask about.
pub const MAX_FILES: usize = 1000;

/// The longest path in a manifest, in bytes.
pub const MAX_PATH: usize = 1024;

/// The longest `ref` in a manifest, in bytes.
pub const MAX_REF: usize = 255;

/// The longest skipped-file reason, in bytes.
pub const MAX_REASON: usize = 256;

/// A repository's quota and retention budget, overridable for tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most bytes a repository's referenced blobs may total.
    pub max_blob_bytes_per_repo: u64,
    /// The most changes a repository may keep.
    pub max_changes_per_repo: usize,
    /// The most bytes every stored blob (referenced or not) may total.
    pub max_blob_bytes_total: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_blob_bytes_per_repo: MAX_BLOB_BYTES_PER_REPO,
            max_changes_per_repo: MAX_CHANGES_PER_REPO,
            max_blob_bytes_total: MAX_BLOB_BYTES_TOTAL,
        }
    }
}

/// Why a store call failed.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum Error {
    /// The manifest or request is not what it should be; the handler answers 400.
    #[error("{0}")]
    Refused(String),
    /// The manifest names a blob that isn't stored; the handler answers 422.
    #[error("the manifest names blob {0}, which isn't stored")]
    Missing(String),
    /// Over a repository's quota; the handler answers 422.
    #[error("{0}")]
    Quota(String),
    /// The store itself failed; the handler answers 500.
    #[error("unpushed store: {0}")]
    Store(String),
}

/// What a change does to one path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Upsert,
    Delete,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Upsert => "upsert",
            Action::Delete => "delete",
        }
    }

    fn parse(text: &str) -> Option<Action> {
        match text {
            "upsert" => Some(Action::Upsert),
            "delete" => Some(Action::Delete),
            _ => None,
        }
    }
}

/// Git's mode for the content mek keeps: a regular file, an executable, or a symlink (whose content is
/// the link target's text). `None` for a deletion.
pub const MODES: [&str; 3] = ["100644", "100755", "120000"];

/// One entry of a manifest's `files`, as parsed and validated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub path: String,
    pub action: Action,
    pub mode: Option<&'static str>,
    pub sha256: Option<String>,
}

/// One entry of a manifest's `skipped`: a file left out, and why (never its content).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skipped {
    pub path: String,
    pub reason: String,
}

/// A change manifest, in its canonical form, ready for [`Unpushed::record`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub repository: String,
    pub base: String,
    /// The branch or detached ref the daemon was on; JSON field `ref`.
    pub reference: String,
    /// The worktree's stable id (SHA-256 hex of the canonical path), never the path itself.
    pub worktree: String,
    /// Whether the change was reviewed and redacted by the user (`--send-redacted`).
    pub redacted: bool,
    pub files: Vec<File>,
    pub skipped: Vec<Skipped>,
    /// The canonical JSON (sorted paths, stable field names), which is the slice-2 contract.
    pub json: Value,
    /// SHA-256 of [`Self::json`], the idempotency key together with [`Self::repository`].
    pub hash: [u8; 32],
    /// Every upsert's SHA-256, sorted and deduplicated, for quota and reference counting.
    pub referenced: Vec<String>,
}

impl Manifest {
    /// Parses and validates the wire JSON, returning its canonical form. [`Error::Refused`] for a shape
    /// or value that isn't what the contract says; the handler answers 400.
    pub fn parse(body: &[u8]) -> Result<Manifest, Error> {
        let value: Value = serde_json::from_slice(body).map_err(|_| Error::Refused("the body isn't JSON".into()))?;
        let obj = value.as_object().ok_or_else(|| Error::Refused("the manifest isn't an object".into()))?;

        let version =
            obj.get("version").and_then(Value::as_u64).ok_or_else(|| Error::Refused("version is missing or not a number".into()))?;
        if version != 1 {
            return Err(Error::Refused(format!("version {version} isn't served; only version 1")));
        }
        let repository = obj.get("repository").and_then(Value::as_str).ok_or_else(|| Error::Refused("repository is missing".into()))?;
        if !valid_repository(repository) {
            return Err(Error::Refused("repository isn't owner/name".into()));
        }
        let base = obj.get("base").and_then(Value::as_str).ok_or_else(|| Error::Refused("base is missing".into()))?;
        if !is_lower_hex(base, 40) {
            return Err(Error::Refused("base isn't a 40-digit lowercase commit id".into()));
        }
        let reference = obj.get("ref").and_then(Value::as_str).ok_or_else(|| Error::Refused("ref is missing".into()))?;
        if reference.is_empty() || reference.len() > MAX_REF || reference.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return Err(Error::Refused("ref is empty, too long, or has control characters".into()));
        }
        let worktree = obj.get("worktree").and_then(Value::as_str).ok_or_else(|| Error::Refused("worktree is missing".into()))?;
        if !is_lower_hex(worktree, 64) {
            return Err(Error::Refused("worktree isn't a 64-digit lowercase id".into()));
        }
        // A client that predates `redacted` omits it; the canonical JSON always emits it, so hashes
        // still agree between the two sides.
        let redacted = match obj.get("redacted") {
            None => false,
            Some(Value::Bool(redacted)) => *redacted,
            Some(_) => return Err(Error::Refused("redacted isn't true or false".into())),
        };

        let files = obj.get("files").and_then(Value::as_array).ok_or_else(|| Error::Refused("files is missing".into()))?;
        if files.len() > MAX_FILES {
            return Err(Error::Refused(format!("more than {MAX_FILES} files")));
        }
        let mut parsed = Vec::with_capacity(files.len());
        for file in files {
            parsed.push(parse_file(file)?);
        }
        let skipped = obj.get("skipped").and_then(Value::as_array).ok_or_else(|| Error::Refused("skipped is missing".into()))?;
        let mut skipped = skipped.iter().map(parse_skipped).collect::<Result<Vec<_>, _>>()?;

        // Canonical order: by path, so the same manifest sent in another order is the same record.
        parsed.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| action_order(a.action).cmp(&action_order(b.action))));
        if parsed.windows(2).any(|w| w[0].path == w[1].path) {
            return Err(Error::Refused("two entries name the same path".into()));
        }
        skipped.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.reason.cmp(&b.reason)));

        let json = canonical_json(repository, base, reference, worktree, redacted, &parsed, &skipped);
        let hash = sha256(&serde_json::to_vec(&json).expect("a JSON value serializes"));
        let mut referenced: Vec<String> = parsed.iter().filter(|f| f.action == Action::Upsert).filter_map(|f| f.sha256.clone()).collect();
        referenced.sort();
        referenced.dedup();

        Ok(Manifest {
            repository: repository.to_owned(),
            base: base.to_owned(),
            reference: reference.to_owned(),
            worktree: worktree.to_owned(),
            redacted,
            files: parsed,
            skipped,
            json,
            hash,
            referenced,
        })
    }
}

fn action_order(action: Action) -> u8 {
    match action {
        Action::Delete => 0,
        Action::Upsert => 1,
    }
}

fn parse_file(value: &Value) -> Result<File, Error> {
    let obj = value.as_object().ok_or_else(|| Error::Refused("a file entry isn't an object".into()))?;
    let path = obj.get("path").and_then(Value::as_str).ok_or_else(|| Error::Refused("a file has no path".into()))?;
    if !valid_path(path) {
        return Err(Error::Refused("a file's path is absolute, empty, has `..`, a NUL or control characters, or is too long".into()));
    }
    let action = Action::parse(obj.get("action").and_then(Value::as_str).unwrap_or_default())
        .ok_or_else(|| Error::Refused("a file's action isn't upsert or delete".into()))?;
    let mode = obj.get("mode").and_then(Value::as_str);
    let sha256 = obj.get("sha256").and_then(Value::as_str);
    match action {
        Action::Upsert => {
            let mode = mode.ok_or_else(|| Error::Refused("an upsert has no mode".into()))?;
            let mode = MODES
                .iter()
                .copied()
                .find(|known| *known == mode)
                .ok_or_else(|| Error::Refused("an upsert's mode isn't 100644, 100755 or 120000".into()))?;
            let sha256 = sha256.ok_or_else(|| Error::Refused("an upsert has no sha256".into()))?;
            if !is_lower_hex(sha256, 64) {
                return Err(Error::Refused("an upsert's sha256 isn't 64 lowercase hex digits".into()));
            }
            Ok(File { path: path.to_owned(), action, mode: Some(mode), sha256: Some(sha256.to_owned()) })
        }
        Action::Delete => {
            if mode.is_some() || sha256.is_some() {
                return Err(Error::Refused("a delete has a mode or a sha256".into()));
            }
            Ok(File { path: path.to_owned(), action, mode: None, sha256: None })
        }
    }
}

fn parse_skipped(value: &Value) -> Result<Skipped, Error> {
    let obj = value.as_object().ok_or_else(|| Error::Refused("a skipped entry isn't an object".into()))?;
    let path = obj.get("path").and_then(Value::as_str).ok_or_else(|| Error::Refused("a skipped entry has no path".into()))?;
    if !valid_path(path) {
        return Err(Error::Refused("a skipped path is absolute, empty, has `..`, a NUL or control characters, or is too long".into()));
    }
    let reason = obj.get("reason").and_then(Value::as_str).ok_or_else(|| Error::Refused("a skipped entry has no reason".into()))?;
    if reason.is_empty() || reason.len() > MAX_REASON || reason.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(Error::Refused("a skipped reason is empty, too long, or has control characters".into()));
    }
    Ok(Skipped { path: path.to_owned(), reason: reason.to_owned() })
}

/// Whether `path` is a relative path without `.`/`..` components, NUL or control characters, within
/// [`MAX_PATH`] bytes.
pub fn valid_path(path: &str) -> bool {
    if path.is_empty() || path.len() > MAX_PATH || path.starts_with('/') {
        return false;
    }
    if path.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7f) {
        return false;
    }
    !path.split('/').any(|component| component.is_empty() || component == "." || component == "..")
}

/// Whether `text` is `owner/name`, as GitHub writes repository names.
pub fn valid_repository(text: &str) -> bool {
    let Some((owner, name)) = text.split_once('/') else { return false };
    let ok = |part: &str| {
        !part.is_empty()
            && !part.chars().all(|c| c == '.')
            && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    ok(owner) && ok(name)
}

/// Whether `text` has exactly `len` lowercase hex digits.
fn is_lower_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The canonical manifest JSON: sorted paths, stable field names. The client builds the same shape with
/// the same field order, so the server's hash matches the client's (crates/mek-cli/src/daemon.rs).
fn canonical_json(
    repository: &str,
    base: &str,
    reference: &str,
    worktree: &str,
    redacted: bool,
    files: &[File],
    skipped: &[Skipped],
) -> Value {
    let files = files.iter().map(|f| serde_json::json!({"path": f.path, "action": f.action.as_str(), "mode": f.mode, "sha256": f.sha256}));
    let skipped = skipped.iter().map(|s| serde_json::json!({"path": s.path, "reason": s.reason}));
    serde_json::json!({
        "version": 1,
        "repository": repository,
        "base": base,
        "ref": reference,
        "worktree": worktree,
        "redacted": redacted,
        "files": files.collect::<Vec<_>>(),
        "skipped": skipped.collect::<Vec<_>>(),
    })
}

/// SHA-256 of `data`.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    out.copy_from_slice(ring::digest::digest(&SHA256, data).as_ref());
    out
}

/// One quarantine row: content a scan found a secret in, by reference only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quarantine {
    pub repository: String,
    /// A safe reference to where it came from: `blob sha256:<hash>` or `change sha256:<manifest-hash>`.
    pub source: String,
    /// erk's safe report JSON v1, or `None` when the scan itself failed.
    pub report: Option<String>,
    /// For a failed scan, a safe reason; `None` when there is a report.
    pub reason: Option<String>,
    pub created_at: Duration,
}

/// Where blobs and changes are. Each method happens whole or not at all, and sending the same request
/// again changes nothing more.
pub trait Unpushed: Send + Sync {
    /// The hashes, in the order asked, that aren't in the store.
    fn missing<'a>(&'a self, hashes: &'a [String]) -> BoxFut<'a, Result<Vec<String>, Error>>;

    /// Stores a blob, addressed by `hash` (already checked to be SHA-256 of `bytes`). Storing the same
    /// content again changes nothing. `now` stamps the blob's age, from the caller's clock.
    fn put_blob<'a>(&'a self, hash: &'a str, bytes: &'a [u8], now: Duration) -> BoxFut<'a, Result<(), Error>>;

    /// Blob `hash`'s content, or `None` when it isn't stored: what a box run's machine fetches for its overlay.
    fn blob<'a>(&'a self, hash: &'a str) -> BoxFut<'a, Result<Option<Vec<u8>>, Error>>;

    /// Records a manifest, idempotently by `(repository, hash)`. Enforces the per-repository change-count
    /// cap and byte quota, and that every referenced blob is stored. `now` stamps the change's age.
    fn record<'a>(&'a self, manifest: &'a Manifest, now: Duration) -> BoxFut<'a, Result<ChangeId, Error>>;

    /// Quarantines content by reference (`quarantine.repository` and `.source`), under the same
    /// per-repository change-count cap as a change. A `(repository, source)` quarantined again
    /// changes nothing. Returns whether a new row was added.
    fn quarantine(&self, quarantine: &Quarantine) -> BoxFut<'_, Result<bool, Error>>;

    /// The quarantine rows, oldest first, for the conformance suite and tests.
    fn quarantined(&self) -> BoxFut<'_, Result<Vec<Quarantine>, Error>>;

    /// Prunes changes, quarantines and blobs older than `now - older_than`. Returns how many changes
    /// and quarantines were pruned. The caller runs this on an authenticated write, never on a timer.
    fn prune(&self, now: Duration, older_than: Duration) -> BoxFut<'_, Result<usize, Error>>;
}

#[cfg(any(test, feature = "conformance"))]
pub mod conformance {
    //! The [`Unpushed`] contract as one suite, run on [`MemUnpushed`](super::MemUnpushed) here and on
    //! `PgUnpushed` in the e2e suite. `now` is passed in explicitly, so the two stores run identically.

    use super::{Error, Limits, Manifest, Quarantine, Unpushed, sha256};
    use serde_json::{Value, json};
    use std::sync::Arc;
    use std::time::Duration;

    fn hex(hash: &[u8; 32]) -> String {
        hash.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn blob(n: u8) -> ([u8; 32], Vec<u8>) {
        let bytes = vec![n; 64];
        (sha256(&bytes), bytes)
    }

    fn manifest(repository: &str, base: &str, files: Value) -> Manifest {
        let body = serde_json::to_vec(&json!({
            "version": 1,
            "repository": repository,
            "base": base,
            "ref": "main",
            "worktree": "a".repeat(64),
            "files": files,
            "skipped": [],
        }))
        .expect("JSON");
        Manifest::parse(&body).expect("a manifest")
    }

    fn upsert(path: &str, hash: &str) -> Value {
        json!({"path": path, "action": "upsert", "mode": "100644", "sha256": hash})
    }

    /// The whole contract, building a fresh store of each kind for each part. `make` builds a store with
    /// the given limits, so the same suite runs on memory and on Postgres.
    pub async fn run(make: impl Fn(Limits) -> Arc<dyn Unpushed>) {
        let limits =
            |max_blob_bytes_per_repo, max_changes_per_repo| Limits { max_blob_bytes_per_repo, max_changes_per_repo, ..Limits::default() };
        idempotent_and_missing(&*make(limits(1 << 20, 1000))).await;
        change_count_cap(&*make(limits(1 << 20, 1))).await;
        byte_quota(&*make(limits(64, 1000))).await;
        retention(&*make(Limits::default())).await;
        quarantine_counts_against_the_same_cap(&*make(limits(1 << 20, 1))).await;
        quarantine_is_by_reference_and_pruned(&*make(Limits::default())).await;
    }

    /// Uploading blobs nothing references is capped too: two distinct 64-byte blobs don't fit a
    /// 64-byte total, and storing the same blob again still succeeds. Run on a fresh store (memory
    /// always; Postgres after clearing the unpushed tables, since blobs are global across repositories).
    pub async fn total_blob_cap(store: &dyn Unpushed) {
        let (a, bytes_a) = blob(1);
        let (b, bytes_b) = blob(2);
        let (ha, hb) = (hex(&a), hex(&b));
        let now = Duration::from_secs(1000);
        store.put_blob(&ha, &bytes_a, now).await.expect("the first blob fits");
        store.put_blob(&ha, &bytes_a, now).await.expect("the same blob again changes nothing");
        assert!(matches!(store.put_blob(&hb, &bytes_b, now).await, Err(Error::Quota(_))), "a second distinct blob is over the total");
    }

    /// The exchange: hashes first, only the missing files uploaded, and a record that replays as one row.
    async fn idempotent_and_missing(store: &dyn Unpushed) {
        let (a, bytes_a) = blob(1);
        let (b, bytes_b) = blob(2);
        let (ha, hb) = (hex(&a), hex(&b));
        let now = Duration::from_secs(1000);

        assert_eq!(store.missing(&[ha.clone(), hb.clone()]).await, Ok(vec![ha.clone(), hb.clone()]));
        store.put_blob(&ha, &bytes_a, now).await.expect("store a");
        assert_eq!(store.missing(&[ha.clone(), hb.clone()]).await, Ok(vec![hb.clone()]));
        store.put_blob(&ha, &bytes_a, now).await.expect("store a again, idempotently");
        assert_eq!(store.blob(&ha).await, Ok(Some(bytes_a.clone())), "a stored blob reads back whole");
        assert_eq!(store.blob(&hb).await, Ok(None), "a blob not stored reads as none");

        let first = manifest("conformance/o", &"1".repeat(40), json!([upsert("f", &ha)]));
        let id = store.record(&first, now).await.expect("record");
        assert_eq!(store.record(&first, now).await, Ok(id), "the same manifest is the same record");
        let other_base = manifest("conformance/o", &"2".repeat(40), json!([upsert("f", &ha)]));
        assert_ne!(store.record(&other_base, now).await, Ok(id), "another base is another record");

        let missing = manifest("conformance/o", &"3".repeat(40), json!([upsert("g", &hb)]));
        assert_eq!(store.record(&missing, now).await, Err(Error::Missing(hb.clone())));
        store.put_blob(&hb, &bytes_b, now).await.expect("store b");
    }

    /// The change-count cap refuses a second change, and a replay still succeeds (it adds no row).
    async fn change_count_cap(store: &dyn Unpushed) {
        let (a, bytes_a) = blob(1);
        let ha = hex(&a);
        let now = Duration::from_secs(1000);
        store.put_blob(&ha, &bytes_a, now).await.expect("store a");

        let cap = manifest("conformance/cap", &"1".repeat(40), json!([upsert("f", &ha)]));
        let id = store.record(&cap, now).await.expect("the first fits");
        let over = manifest("conformance/cap", &"2".repeat(40), json!([upsert("f", &ha)]));
        assert!(matches!(store.record(&over, now).await, Err(Error::Quota(_))), "a second change is over the cap");
        assert_eq!(store.record(&cap, now).await, Ok(id), "a replay is not refused");
    }

    /// The byte quota counts each blob once, however many changes name it.
    async fn byte_quota(store: &dyn Unpushed) {
        let (a, bytes_a) = blob(1);
        let (b, bytes_b) = blob(2);
        let (ha, hb) = (hex(&a), hex(&b));
        let now = Duration::from_secs(1000);
        store.put_blob(&ha, &bytes_a, now).await.expect("store a");
        store.put_blob(&hb, &bytes_b, now).await.expect("store b");

        let first = manifest("conformance/bytes", &"1".repeat(40), json!([upsert("f", &ha)]));
        let shared = manifest("conformance/bytes", &"2".repeat(40), json!([upsert("f", &ha)]));
        store.record(&first, now).await.expect("one blob fits the 64-byte quota");
        store.record(&shared, now).await.expect("the same blob twice is still one blob");
        let big = manifest("conformance/bytes", &"3".repeat(40), json!([upsert("g", &hb)]));
        assert!(matches!(store.record(&big, now).await, Err(Error::Quota(_))), "two distinct blobs are over the byte quota");
    }

    /// Retention prunes old changes and the blobs they leave unreferenced, and keeps what is still named.
    /// Its synthetic timestamps start before the other subtests' 1000 s so a shared store (Postgres)
    /// prunes only this test's old change, not changes earlier subtests left behind.
    async fn retention(store: &dyn Unpushed) {
        // Blobs of their own: earlier subtests already stored 1 and 2 (with their own, newer, ages).
        let (a, bytes_a) = blob(4);
        let (b, bytes_b) = blob(5);
        let (ha, hb) = (hex(&a), hex(&b));
        let base = Duration::from_secs(10);

        store.put_blob(&ha, &bytes_a, base).await.expect("store a");
        store.put_blob(&hb, &bytes_b, base).await.expect("store b");

        let old = manifest("conformance/retention", &"1".repeat(40), json!([upsert("old", &ha)]));
        let old_id = store.record(&old, base).await.expect("an old change");
        // A second change, a little later, keeps blob b referenced after the first is pruned.
        let kept = manifest("conformance/retention", &"2".repeat(40), json!([upsert("kept", &hb)]));
        let kept_id = store.record(&kept, base + Duration::from_secs(10)).await.expect("a newer change");

        // Cutoff at base + 5s: the old change goes, the newer one stays.
        let pruned = store.prune(base + Duration::from_secs(20), Duration::from_secs(15)).await.expect("prune");
        assert_eq!(pruned, 1, "one change is older than the cutoff");
        assert_eq!(store.missing(std::slice::from_ref(&ha)).await, Ok(vec![ha.clone()]), "the old change's blob is orphaned and pruned");
        assert_eq!(store.missing(std::slice::from_ref(&hb)).await, Ok(vec![]), "the newer change's blob stays");
        assert_eq!(store.record(&kept, base + Duration::from_secs(30)).await, Ok(kept_id), "the kept change replays as itself");
        assert_ne!(store.record(&old, base + Duration::from_secs(30)).await, Ok(old_id), "the pruned change records afresh");
    }

    /// A safe report, exactly erk's report JSON v1 shape.
    fn report(source: &str) -> String {
        json!({
            "version": 1,
            "source": source,
            "findings": [{"kind": "github-pat", "placeholder": "[ERK:github-pat:3f9a0c21]", "start": 4, "end": 44}],
            "count": 1,
        })
        .to_string()
    }

    fn quarantine_row(repository: &str, source: &str, at: Duration) -> Quarantine {
        Quarantine {
            repository: repository.to_owned(),
            source: source.to_owned(),
            report: Some(report(source)),
            reason: None,
            created_at: at,
        }
    }

    /// A quarantine counts against the repository's change-count cap, as a change does, and comes
    /// back as stored: by reference, with its report and no input bytes.
    async fn quarantine_counts_against_the_same_cap(store: &dyn Unpushed) {
        let now = Duration::from_secs(1000);
        let row = quarantine_row("conformance/quarantine-cap", "blob sha256:aa", now);
        assert_eq!(store.quarantine(&row).await, Ok(true), "the first fits");
        assert_eq!(store.quarantine(&row).await, Ok(false), "the same source is not a second row");
        let second = quarantine_row("conformance/quarantine-cap", "change sha256:bb", now);
        assert!(matches!(store.quarantine(&second).await, Err(Error::Quota(_))), "a second row is over the cap");

        let (a, bytes_a) = blob(6);
        let ha = hex(&a);
        store.put_blob(&ha, &bytes_a, now).await.expect("store a");
        let change = manifest("conformance/quarantine-cap", &"1".repeat(40), json!([upsert("f", &ha)]));
        assert!(matches!(store.record(&change, now).await, Err(Error::Quota(_))), "a change is over the cap a quarantine filled");

        let stored: Vec<Quarantine> =
            store.quarantined().await.expect("rows").into_iter().filter(|q| q.repository == "conformance/quarantine-cap").collect();
        assert_eq!(stored, vec![row], "the row is kept by reference, with its report");
    }

    /// A quarantine is pruned by the same retention as a change, and a re-quarantine after that is a
    /// new row.
    async fn quarantine_is_by_reference_and_pruned(store: &dyn Unpushed) {
        let base = Duration::from_secs(2000);
        let row = quarantine_row("conformance/quarantine-prune", "blob sha256:cc", base);
        assert_eq!(store.quarantine(&row).await, Ok(true));
        let mine = |rows: Vec<Quarantine>| -> Vec<Quarantine> {
            rows.into_iter().filter(|q| q.repository == "conformance/quarantine-prune").collect()
        };
        assert_eq!(mine(store.quarantined().await.expect("rows")), vec![row.clone()]);
        let _ = store.prune(base + Duration::from_secs(20), Duration::from_secs(15)).await.expect("prune");
        assert!(mine(store.quarantined().await.expect("rows")).is_empty(), "the quarantine is older than the cutoff");
        assert_eq!(store.quarantine(&row).await, Ok(true), "after pruning, the same source is a new row");
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::unpushed::MemUnpushed;

        #[tokio::test]
        async fn mem_store_meets_the_contract() {
            run(|limits| Arc::new(MemUnpushed::with_limits(limits))).await;
        }

        #[tokio::test]
        async fn mem_total_blob_cap_refuses_a_second_distinct_blob() {
            let store = MemUnpushed::with_limits(Limits { max_blob_bytes_total: 64, ..Limits::default() });
            total_blob_cap(&store).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn manifest(files: Value) -> Value {
        json!({
            "version": 1,
            "repository": "o/r",
            "base": "a".repeat(40),
            "ref": "main",
            "worktree": "b".repeat(64),
            "files": files,
            "skipped": [],
        })
    }

    #[test]
    fn parses_and_canonicalizes_a_manifest() {
        let value = manifest(json!([
            {"path": "b", "action": "upsert", "mode": "100644", "sha256": "c".repeat(64)},
            {"path": "a", "action": "delete", "mode": null, "sha256": null},
        ]));
        let parsed = Manifest::parse(&serde_json::to_vec(&value).expect("a JSON value serializes")).expect("a manifest");
        assert_eq!(parsed.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(parsed.referenced, vec!["c".repeat(64)]);
        assert_eq!(parsed.files[1].mode, Some("100644"));
    }

    #[test]
    fn a_manifest_always_carries_redacted_and_defaults_it_to_false() {
        let plain = Manifest::parse(&serde_json::to_vec(&manifest(json!([]))).expect("JSON")).expect("a manifest");
        assert!(!plain.redacted);
        assert_eq!(plain.json["redacted"], false, "the canonical JSON always emits it, so hashes agree");
        let mut value = manifest(json!([]));
        value["redacted"] = json!(true);
        let marked = Manifest::parse(&serde_json::to_vec(&value).expect("JSON")).expect("a manifest");
        assert!(marked.redacted);
        assert_eq!(marked.json["redacted"], true);
        assert_ne!(marked.hash, plain.hash, "the marker is part of the idempotency hash");
    }

    #[test]
    fn a_wrong_shape_is_refused() {
        let wrong = |edit: &dyn Fn(&mut Value)| {
            let mut value = manifest(json!([]));
            edit(&mut value);
            serde_json::to_vec(&value).expect("a JSON value serializes")
        };
        let cases: Vec<(Vec<u8>, &str)> = vec![
            (b"[]".to_vec(), "not an object"),
            (wrong(&|m| m["version"] = json!(2)), "version 2"),
            (wrong(&|m| m["repository"] = json!("not-a-repo")), "repository"),
            (wrong(&|m| m["base"] = json!("A".repeat(40))), "uppercase base"),
            (wrong(&|m| m["worktree"] = json!("short")), "worktree"),
            (wrong(&|m| m["ref"] = json!("a\u{1}b")), "control ref"),
            (wrong(&|m| m["redacted"] = json!("yes")), "redacted not a bool"),
        ];
        for (value, why) in cases {
            assert!(Manifest::parse(&value).is_err(), "{why}");
        }
    }

    #[test]
    fn paths_must_be_relative_without_dot_components() {
        for bad in ["", "/a", "a/../b", "a/./b", "a//b", "a\u{0}b", "a\u{1}b", &"x".repeat(MAX_PATH + 1)] {
            assert!(!valid_path(bad), "{bad:?}");
        }
        for good in ["a", "a/b", "a-b/c.d", ".git/config"] {
            assert!(valid_path(good), "{good:?}");
        }
    }

    #[test]
    fn a_delete_and_an_upsert_have_their_own_shapes() {
        let with = |file: Value| {
            let m = manifest(json!([file]));
            Manifest::parse(&serde_json::to_vec(&m).expect("a JSON value serializes"))
        };
        assert!(with(json!({"path": "a", "action": "delete", "mode": null, "sha256": null})).is_ok());
        assert!(with(json!({"path": "a", "action": "delete", "mode": "100644", "sha256": null})).is_err());
        assert!(with(json!({"path": "a", "action": "upsert", "mode": "100644", "sha256": "c".repeat(64)})).is_ok());
        assert!(with(json!({"path": "a", "action": "upsert", "mode": "100644", "sha256": null})).is_err());
        assert!(with(json!({"path": "a", "action": "upsert", "mode": "040000", "sha256": "c".repeat(64)})).is_err());
    }
}

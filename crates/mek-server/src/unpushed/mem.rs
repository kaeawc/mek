//! In-memory [`Unpushed`], for tests and for a server without a database: the same rules as Postgres.

use super::{ChangeId, Error, Limits, Manifest, Quarantine, Unpushed};
use mek_core::cache::BoxFut;
use mek_core::clock::lock;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::time::Duration;

pub struct MemUnpushed {
    inner: Mutex<Inner>,
    limits: Limits,
}

#[derive(Default)]
struct Inner {
    blobs: BTreeMap<String, Blob>,
    changes: BTreeMap<ChangeId, Row>,
    by_repo_hash: BTreeMap<(String, [u8; 32]), ChangeId>,
    quarantines: BTreeMap<(String, String), Quarantine>,
    next: ChangeId,
}

struct Blob {
    size: u64,
    bytes: Vec<u8>,
    created_at: Duration,
}

struct Row {
    manifest: Manifest,
    created_at: Duration,
}

impl MemUnpushed {
    pub fn new() -> Self {
        MemUnpushed { inner: Mutex::default(), limits: Limits::default() }
    }

    /// The same, with a smaller quota for tests.
    pub fn with_limits(limits: Limits) -> Self {
        MemUnpushed { inner: Mutex::default(), limits }
    }
}

impl Default for MemUnpushed {
    fn default() -> Self {
        MemUnpushed::new()
    }
}

fn record(inner: &mut Inner, manifest: &Manifest, now: Duration, limits: Limits) -> Result<ChangeId, Error> {
    let key = (manifest.repository.clone(), manifest.hash);
    if let Some(id) = inner.by_repo_hash.get(&key) {
        return Ok(*id);
    }

    // A missing blob is refused before a quota message, as Postgres does.
    for hash in &manifest.referenced {
        if !inner.blobs.contains_key(hash) {
            return Err(Error::Missing(hash.clone()));
        }
    }

    // The change-count cap, then the byte quota over the distinct blobs the repository's changes
    // reference: a blob is stored once, so it counts once however many changes name it.
    let count = inner.changes.values().filter(|row| row.manifest.repository == manifest.repository).count();
    let held = inner.quarantines.keys().filter(|(repo, _)| *repo == manifest.repository).count();
    if count.saturating_add(held) >= limits.max_changes_per_repo {
        return Err(Error::Quota(format!("the repository keeps at most {} changes", limits.max_changes_per_repo)));
    }
    let mut hashes: BTreeSet<&String> = inner
        .changes
        .values()
        .filter(|row| row.manifest.repository == manifest.repository)
        .flat_map(|row| row.manifest.referenced.iter())
        .collect();
    hashes.extend(manifest.referenced.iter());
    let total: u64 = hashes.iter().filter_map(|hash| inner.blobs.get(*hash)).map(|blob| blob.size).sum();
    if total > limits.max_blob_bytes_per_repo {
        return Err(Error::Quota(format!("the repository's blobs are capped at {} bytes", limits.max_blob_bytes_per_repo)));
    }

    let id = inner.next + 1;
    inner.next = id;
    inner.changes.insert(id, Row { manifest: manifest.clone(), created_at: now });
    inner.by_repo_hash.insert(key, id);
    Ok(id)
}

fn prune(inner: &mut Inner, cutoff: Duration) -> usize {
    let gone: Vec<ChangeId> = inner.changes.iter().filter(|(_, row)| row.created_at < cutoff).map(|(id, _)| *id).collect();
    for id in &gone {
        let row = inner.changes.remove(id).expect("a change that was there");
        inner.by_repo_hash.remove(&(row.manifest.repository, row.manifest.hash));
    }
    let old_keys: Vec<(String, String)> =
        inner.quarantines.iter().filter(|(_, row)| row.created_at < cutoff).map(|(key, _)| key.clone()).collect();
    // A quarantined source follows the same retention as a change.
    for key in &old_keys {
        inner.quarantines.remove(key);
    }
    let pruned = gone.len().saturating_add(old_keys.len());
    if gone.is_empty() {
        return pruned;
    }
    // A blob goes only if it is no longer referenced by any remaining change, and is itself old.
    let referenced: BTreeSet<&String> = inner.changes.values().flat_map(|row| row.manifest.referenced.iter()).collect();
    let orphaned: Vec<String> = inner
        .blobs
        .iter()
        .filter(|(hash, blob)| blob.created_at < cutoff && !referenced.contains(*hash))
        .map(|(hash, _)| hash.clone())
        .collect();
    for hash in orphaned {
        inner.blobs.remove(&hash);
    }
    pruned
}

fn ready<'a, T: Send + 'a>(value: T) -> BoxFut<'a, T> {
    Box::pin(std::future::ready(value))
}

impl Unpushed for MemUnpushed {
    fn missing<'a>(&'a self, hashes: &'a [String]) -> BoxFut<'a, Result<Vec<String>, Error>> {
        let inner = lock(&self.inner);
        ready(Ok(hashes.iter().filter(|hash| !inner.blobs.contains_key(*hash)).cloned().collect()))
    }

    fn put_blob<'a>(&'a self, hash: &'a str, bytes: &'a [u8], now: Duration) -> BoxFut<'a, Result<(), Error>> {
        let mut inner = lock(&self.inner);
        if inner.blobs.contains_key(hash) {
            return ready(Ok(()));
        }
        let total: u64 = inner.blobs.values().map(|blob| blob.size).sum();
        let size = bytes.len() as u64;
        if total.saturating_add(size) > self.limits.max_blob_bytes_total {
            return ready(Err(Error::Quota(format!("the stored blobs are capped at {} bytes", self.limits.max_blob_bytes_total))));
        }
        inner.blobs.insert(hash.to_owned(), Blob { size, bytes: bytes.to_vec(), created_at: now });
        ready(Ok(()))
    }

    fn blob<'a>(&'a self, hash: &'a str) -> BoxFut<'a, Result<Option<Vec<u8>>, Error>> {
        ready(Ok(lock(&self.inner).blobs.get(hash).map(|blob| blob.bytes.clone())))
    }

    fn record<'a>(&'a self, manifest: &'a Manifest, now: Duration) -> BoxFut<'a, Result<ChangeId, Error>> {
        ready(record(&mut lock(&self.inner), manifest, now, self.limits))
    }

    fn quarantine(&self, quarantine: &Quarantine) -> BoxFut<'_, Result<bool, Error>> {
        let mut inner = lock(&self.inner);
        let key = (quarantine.repository.clone(), quarantine.source.clone());
        if inner.quarantines.contains_key(&key) {
            return ready(Ok(false));
        }
        let count = inner.changes.values().filter(|row| row.manifest.repository == quarantine.repository).count();
        let held = inner.quarantines.keys().filter(|(repo, _)| *repo == quarantine.repository).count();
        if count.saturating_add(held) >= self.limits.max_changes_per_repo {
            return ready(Err(Error::Quota(format!("the repository keeps at most {} changes", self.limits.max_changes_per_repo))));
        }
        inner.quarantines.insert(key, quarantine.clone());
        ready(Ok(true))
    }

    fn quarantined(&self) -> BoxFut<'_, Result<Vec<Quarantine>, Error>> {
        let inner = lock(&self.inner);
        ready(Ok(inner.quarantines.values().cloned().collect()))
    }

    fn prune(&self, now: Duration, older_than: Duration) -> BoxFut<'_, Result<usize, Error>> {
        let cutoff = now.saturating_sub(older_than);
        ready(Ok(prune(&mut lock(&self.inner), cutoff)))
    }
}

//! A run's files from mek's own git mirror (#217) instead of GitHub's API: one fetch of the commits a
//! pull request adds, then a tree, a diff and every file a function reads from local git, whatever the
//! repository's size. A repository with 1,800 Rust files (40 MB) is one `git cat-file --batch` here, where
//! the API took one round trip per file.
//!
//! Anything the mirror can't answer falls back to the API in the caller, so a mirror that is missing or
//! broken costs time, never an answer.

use crate::api::{File, Sha, TreeEntry};
use std::sync::{Arc, Mutex};

/// A repository's mirror, with one reader shared by the run's calls.
#[derive(Clone)]
pub(crate) struct Mirror {
    store: Arc<mek_git::Store>,
    name: mek_git::Name,
    reader: Arc<Mutex<Option<mek_git::Reader>>>,
}

impl Mirror {
    pub(crate) fn new(store: Arc<mek_git::Store>, name: mek_git::Name) -> Mirror {
        Mirror { store, name, reader: Arc::new(Mutex::new(None)) }
    }

    /// Every file of `at`'s tree, as [`crate::api::InstallationApi::tree_entries`] lists them.
    pub(crate) async fn tree(&self, at: &Sha) -> Result<Vec<TreeEntry>, mek_git::Error> {
        let (store, name, at) = (self.store.clone(), self.name.clone(), at.as_str().to_owned());
        let listed = blocking(move || store.tree(&name, &at)).await?;
        Ok(listed
            .into_iter()
            .filter(|entry| matches!(entry.kind.as_str(), "blob" | "commit"))
            .filter_map(|entry| mek_runs::Kind::from_mode(&entry.mode).map(|kind| TreeEntry { path: entry.path, kind, sha: entry.object }))
            .collect())
    }

    /// What `head` changed since it met `base`, as [`crate::api::InstallationApi::changed_files`] lists it.
    pub(crate) async fn changed(&self, base: &Sha, head: &Sha) -> Result<Vec<String>, mek_git::Error> {
        let (store, name) = (self.store.clone(), self.name.clone());
        let (base, head) = (base.as_str().to_owned(), head.as_str().to_owned());
        blocking(move || store.changed(&name, &base, &head)).await
    }

    /// The file at `path` in `at`, if it has at most `max` bytes.
    pub(crate) async fn file(&self, at: &Sha, path: &str, max: usize) -> Result<File, mek_git::Error> {
        let (this, at, path) = (self.clone(), at.as_str().to_owned(), path.to_owned());
        let blob = blocking(move || this.read(&at, &path, max)).await?;
        Ok(match blob {
            mek_git::Blob::Missing => File::Missing,
            mek_git::Blob::TooLarge(_) => File::TooLarge,
            mek_git::Blob::Bytes(bytes) => File::Bytes(bytes.into()),
        })
    }

    /// [`Mirror::file`] for a thread that may block: the run's one reader, started on first use and again
    /// after it failed.
    pub(crate) fn read(&self, at: &str, path: &str, max: usize) -> Result<mek_git::Blob, mek_git::Error> {
        let mut reader = mek_core::clock::lock(&self.reader);
        if reader.is_none() {
            *reader = Some(self.store.reader(&self.name)?);
        }
        let Some(open) = reader.as_mut() else { return Err(mek_git::Error::Read("no reader".to_owned())) };
        let read = open.read(at, path, max);
        if matches!(read, Err(mek_git::Error::Read(_))) {
            *reader = None;
        }
        read
    }

    /// The blobs named by `ids`, in order, each if it has at most `max` bytes: one pipelined pass of the same
    /// reader, with no round trip per file. Blocks: call it from a blocking thread.
    pub(crate) fn blobs(&self, ids: &[&str], max: usize) -> Result<Vec<mek_git::Blob>, mek_git::Error> {
        let mut reader = mek_core::clock::lock(&self.reader);
        if reader.is_none() {
            *reader = Some(self.store.reader(&self.name)?);
        }
        let Some(open) = reader.as_mut() else { return Err(mek_git::Error::Read("no reader".to_owned())) };
        let read = open.read_many(ids, max);
        if matches!(read, Err(mek_git::Error::Read(_))) {
            *reader = None;
        }
        read
    }
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, mek_git::Error> + Send + 'static) -> Result<T, mek_git::Error> {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|_| Err(mek_git::Error::Read("the mirror's reader stopped".to_owned())))
}

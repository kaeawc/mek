//! Findings kept by the hash of the bytes and the configuration that produced them.
//!
//! A file whose bytes and lint levels are the same gets its earlier findings without a parse. The
//! key has no path in it, so a moved file and a copy hit too, and so does another branch's: the
//! store can be shared by every checkout of a repository.

use crate::{Config, Finding};
use ring::digest;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Bumped when a lint's answer changes without its name or the configuration changing.
const ALGORITHM: u32 = 1;

/// Findings by key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cache {
    entries: BTreeMap<String, Vec<Finding>>,
}

impl Cache {
    /// The key of `bytes` under `config`: SHA-256, in hex.
    #[must_use]
    pub fn key(config: &Config, bytes: &[u8]) -> String {
        let mut ctx = digest::Context::new(&digest::SHA256);
        ctx.update(format!("lintproto {ALGORITHM} {}\n{config:?}\n", env!("CARGO_PKG_VERSION")).as_bytes());
        ctx.update(bytes);
        let mut hex = String::with_capacity(64);
        for byte in ctx.finish().as_ref() {
            let _ = write!(hex, "{byte:02x}");
        }
        hex
    }

    /// The findings kept under `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&[Finding]> {
        self.entries.get(key).map(Vec::as_slice)
    }

    /// Keep `findings` under `key`.
    pub fn insert(&mut self, key: String, findings: Vec<Finding>) {
        self.entries.insert(key, findings);
    }

    /// How many entries it holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether it holds none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Read a cache written by [`Cache::to_bytes`]. Bytes that aren't one give an empty cache: a
    /// cache is never a reason to fail.
    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Cache {
        serde_json::from_slice(bytes).unwrap_or_default()
    }

    /// The cache as bytes to store.
    ///
    /// # Panics
    /// Never: the types serialize.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a map of strings to findings serializes")
    }
}

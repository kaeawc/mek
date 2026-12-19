//! Lint levels, read from the `[workspace.lints]` and `[lints]` tables of a `Cargo.toml`.

use crate::Lint;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What a lint does when it fires.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Allow,
    Warn,
    Deny,
    /// Like deny, and a nearer `#[allow]` can't lower it.
    Forbid,
}

impl Level {
    fn parse(word: &str) -> Option<Level> {
        match word {
            "allow" => Some(Level::Allow),
            "warn" => Some(Level::Warn),
            "deny" => Some(Level::Deny),
            "forbid" => Some(Level::Forbid),
            _ => None,
        }
    }

    /// The word clippy prints before a finding.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Level::Allow => "allow",
            Level::Warn => "warning",
            Level::Deny | Level::Forbid => "error",
        }
    }
}

/// Which lints run, at what level, and the `clippy.toml` options the ported lints read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    levels: BTreeMap<Lint, Level>,
    /// `too-many-arguments-threshold` in clippy.toml.
    pub too_many_arguments_threshold: usize,
    /// `type-complexity-threshold` in clippy.toml.
    pub type_complexity_threshold: u64,
    /// Lints the crate root's `#![allow]` allows for the whole crate; true when only in test code.
    allowed_in_crate: BTreeMap<Lint, bool>,
}

impl Default for Config {
    /// Clippy's defaults for the ported lints: the ones in its default groups warn, the
    /// restriction lints are off, and rustc's lint against unsafe code is off.
    fn default() -> Config {
        let levels = Lint::ALL.iter().map(|&l| (l, l.default_level())).collect();
        Config { levels, too_many_arguments_threshold: 7, type_complexity_threshold: 250, allowed_in_crate: BTreeMap::new() }
    }
}

impl Config {
    /// The level of `lint`.
    #[must_use]
    pub fn level(&self, lint: Lint) -> Level {
        self.levels.get(&lint).copied().unwrap_or(Level::Allow)
    }

    /// Set the level of `lint`.
    pub fn set(&mut self, lint: Lint, level: Level) {
        self.levels.insert(lint, level);
    }

    /// Take the crate-level allows of a crate root's source (`#![allow(..)]`, `#![cfg_attr(test, allow(..))]`)
    /// as applying to every file of the crate: a file doesn't see the root's attributes by itself.
    pub fn allow_from_crate_root(&mut self, root_source: &str) {
        for (lint, test_only) in crate::source::crate_allows(root_source) {
            let only = self.allowed_in_crate.get(&lint).is_none_or(|&t| t) && test_only;
            self.allowed_in_crate.insert(lint, only);
        }
    }

    /// Is `lint` allowed by the crate root, in test code (`test`) or anywhere?
    pub(crate) fn allowed_by_crate(&self, lint: Lint, test: bool) -> bool {
        self.allowed_in_crate.get(&lint).is_some_and(|&test_only| test || !test_only)
    }

    /// Apply the lint tables of one manifest on top of `self`: `[workspace.lints.*]` when
    /// `workspace` is true (the root), else `[lints.*]`, which `workspace = true` hands to the
    /// root's. A lint this tool doesn't port is ignored; a malformed entry is an error naming it.
    ///
    /// # Errors
    /// The manifest isn't TOML, or a lint's level isn't `allow`, `warn`, `deny` or `forbid`.
    pub fn apply_manifest(&mut self, text: &str, workspace: bool) -> Result<(), String> {
        let doc: toml::Table = text.parse().map_err(|e| format!("manifest: {e}"))?;
        let root = if workspace { doc.get("workspace").and_then(toml::Value::as_table) } else { Some(&doc) };
        let Some(lints) = root.and_then(|r| r.get("lints")).and_then(toml::Value::as_table) else {
            return Ok(());
        };
        for (tool, prefix) in [("rust", ""), ("clippy", "clippy::")] {
            let Some(table) = lints.get(tool).and_then(toml::Value::as_table) else { continue };
            for (name, value) in table {
                let word = match value {
                    toml::Value::String(s) => s.as_str(),
                    toml::Value::Table(t) => t.get("level").and_then(toml::Value::as_str).unwrap_or(""),
                    _ => "",
                };
                let level = Level::parse(word).ok_or_else(|| format!("lint {tool}::{name}: level {word:?}"))?;
                if let Some(lint) = Lint::from_name(&format!("{prefix}{name}")) {
                    self.set(lint, level);
                }
            }
        }
        Ok(())
    }
}

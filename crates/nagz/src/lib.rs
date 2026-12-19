//! The clippy lints that need no type check, run on a file's syntax (docs/clippy-small-tools.md).
//!
//! One file in, its findings out: nothing here resolves a name or asks for a type, so a file answers by itself and the
//! answer depends on its bytes alone. [`tree`] runs a whole tree on every core and keeps each file's answer under the
//! hash of its bytes.
//!
//! Where a lint needs a type clippy has one and this has none, this reports what the syntax shows and says so in the
//! lint's own doc: `unwrap_used` reports every `.unwrap()`, whatever the receiver is.

pub mod tree;

mod rules;

use std::fmt;

use serde::{Deserialize, Serialize};

/// A lint this checks, named as clippy names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lint {
    /// `&[b'a', b'b']`, which `b"ab"` says better. Clippy skips an array with a comment inside; the syntax tree has no
    /// comments, so this reports it.
    ByteCharSlices,
    /// `dbg!(..)`.
    DbgMacro,
    /// `todo!(..)`.
    Todo,
    /// `.unwrap()` or `.unwrap_err()` with no arguments. Clippy reports it only on an `Option` or a `Result`; this has no types, so it
    /// reports a method of that name on anything.
    UnwrapUsed,
    /// A function with more parameters than [`Config::too_many_arguments`] (`self` counts).
    TooManyArguments,
    /// A type whose score passes [`Config::type_complexity`], scored as clippy scores it.
    TypeComplexity,
}

impl Lint {
    /// Every lint, in the order reports list them.
    pub const ALL: &'static [Lint] =
        &[Lint::ByteCharSlices, Lint::DbgMacro, Lint::Todo, Lint::UnwrapUsed, Lint::TooManyArguments, Lint::TypeComplexity];

    /// The name after `clippy::`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Lint::ByteCharSlices => "byte_char_slices",
            Lint::DbgMacro => "dbg_macro",
            Lint::Todo => "todo",
            Lint::UnwrapUsed => "unwrap_used",
            Lint::TooManyArguments => "too_many_arguments",
            Lint::TypeComplexity => "type_complexity",
        }
    }

    /// The lint named `name`, with or without its `clippy::`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Lint> {
        let name = name.strip_prefix("clippy::").unwrap_or(name);
        Lint::ALL.iter().copied().find(|l| l.name() == name)
    }
}

impl fmt::Display for Lint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "clippy::{}", self.name())
    }
}

/// What the lints read: clippy's own defaults, and whether a suppression counts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Config {
    /// Which lints run.
    pub lints: Vec<Lint>,
    /// `too-many-arguments-threshold`: a function with more is reported.
    pub too_many_arguments: usize,
    /// `type-complexity-threshold`: a type scoring more is reported.
    pub type_complexity: u64,
    /// Report a site that `#[allow(clippy::..)]` or `#[expect(clippy::..)]` covers, as clippy's `--force-warn` does.
    /// The way to compare with clippy: what it reports under `--force-warn` is every site, suppressed or not.
    pub ignore_suppressions: bool,
}

impl Default for Config {
    fn default() -> Config {
        Config { lints: Lint::ALL.to_vec(), too_many_arguments: 7, type_complexity: 250, ignore_suppressions: false }
    }
}

/// A lint an attribute allows, and whether only in a test build: `#[cfg_attr(test, allow(..))]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Suppression {
    pub lint: Lint,
    pub test_only: bool,
}

/// `mod name;`: a module in another file, with what its attributes allow and whether it exists only in a test build.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModDecl {
    pub name: String,
    pub suppressions: Vec<Suppression>,
    pub test: bool,
}

/// What one file says: its findings, and what it passes to the files it declares as modules, which the file alone
/// can't apply (an `#![allow]` at the top of `tests.rs` covers `tests/ported.rs`). [`tree`] joins them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Analysis {
    pub findings: Vec<Finding>,
    /// What the file's inner attributes (`#![allow(..)]`) allow in every file below it.
    pub inner: Vec<Suppression>,
    pub modules: Vec<ModDecl>,
}

/// One place a lint reports: a line from 1 and a column from 0 in characters, where clippy points: the start of the whole
/// expression for a method call, so a chain split over lines is reported on its first line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Finding {
    pub line: u32,
    pub column: u32,
    pub lint: Lint,
    /// Inside code that exists only in a test build (`#[cfg(test)]`, `#[test]`).
    pub in_test: bool,
}

/// The file isn't Rust that `syn` parses.
#[derive(Debug, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

/// What one file's source says, its findings in line order.
///
/// # Errors
///
/// When the source isn't one `syn` parses. Clippy would have stopped at the compiler's own error first.
pub fn analyze(source: &str, config: &Config) -> Result<Analysis, ParseError> {
    let file = syn::parse_file(source).map_err(|e| ParseError { line: e.span().start().line, message: e.to_string() })?;
    let mut analysis = rules::check_file(&file, config);
    analysis.findings.sort();
    analysis.findings.dedup();
    Ok(analysis)
}

/// The findings of one file's source alone, in line order: what [`analyze`] finds, without what the files above it
/// in the module tree allow.
///
/// # Errors
///
/// As [`analyze`].
pub fn check_source(source: &str, config: &Config) -> Result<Vec<Finding>, ParseError> {
    analyze(source, config).map(|a| a.findings)
}

#[cfg(test)]
mod tests;

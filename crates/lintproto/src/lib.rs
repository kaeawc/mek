//! The syntax tier of a clippy replacement: lints that need a parse and nothing else, run on
//! rust-analyzer's parser, with a cache keyed by a file's bytes (docs/lint-engine.md).
//!
//! A prototype. It answers what real clippy answers for the lints in [`Lint`] when the answer
//! needs no types, and says where it can't: [`Lint::gap`] names what each lint gets wrong without
//! them. Findings print in clippy's shape (`warning: ... --> file:line:col`) with the lint's name.

mod cache;
mod config;
mod lints;
mod source;
mod tree;

pub use cache::Cache;
pub use config::{Config, Level};
pub use lints::Lint;
pub use source::{Finding, lint_source, lint_source_in};
pub use tree::{Report, lint_tree};

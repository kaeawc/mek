//! Runs a repository's pipeline (docs/design.md): a psychoscript program whose calls are jobs.
//!
//! The program is a stranger's text as soon as a pull request changes it, and the interpreter's own limits don't
//! hold it: one regular expression, or `'a'.repeat(1e6).replaceAll('a', 'b'.repeat(1e6))`, takes gigabytes or never
//! ends, and nothing can stop a thread. So each program has a [process](program) of its own, which is mek itself
//! started again, without its environment and under limits that the kernel keeps. It can only ask, on its output.
//! The [`Runner`] answers, keeps the jobs in the store and decides: **a program can't make a run green.**

#![deny(clippy::arithmetic_side_effects)]

mod functions;
mod message;
mod process;
pub mod program;
mod runner;

pub use functions::Asked;
pub use runner::{Ended, Host, Program, Runner, Settings};

/// The subcommand of `mek` that calls [`program::main`].
pub const COMMAND: &str = "pipeline-program";

//! What every server mek can ask has to answer.

use crate::error::Error;
use crate::host::Repository;
use crate::model::{Checks, Filter, Job, Quota, Run, Runs};
use crate::text::Text;
use std::future::Future;
use std::pin::Pin;

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A server with CI in it.
///
/// What one can't do is [`Error::Unsupported`], which says why; that is what each method does until a
/// backend has its own. Never an empty list: that means that there is nothing.
pub trait Backend: Send + Sync {
    /// The host, as people write it.
    fn host(&self) -> &str;

    /// Why this backend lacks an operation.
    fn lacks(&self) -> &'static str;

    /// Runs, newest first.
    fn runs<'a>(&'a self, _repo: &'a Repository, _filter: &'a Filter) -> BoxFut<'a, Result<Runs, Error>> {
        unsupported(self.host(), self.lacks(), "list runs")
    }

    fn run<'a>(&'a self, _repo: &'a Repository, _run: u64) -> BoxFut<'a, Result<Run, Error>> {
        unsupported(self.host(), self.lacks(), "show a run")
    }

    /// Every job of a run's last attempt.
    fn jobs<'a>(&'a self, _repo: &'a Repository, _run: u64) -> BoxFut<'a, Result<Vec<Job>, Error>> {
        unsupported(self.host(), self.lacks(), "list a run's jobs")
    }

    /// A finished job's log.
    fn log<'a>(&'a self, _repo: &'a Repository, _job: u64) -> BoxFut<'a, Result<Text, Error>> {
        unsupported(self.host(), self.lacks(), "show a job's log")
    }

    /// The checks on a pull request's newest commit, and what is still to come.
    fn checks<'a>(&'a self, _repo: &'a Repository, _pull: u64) -> BoxFut<'a, Result<Checks, Error>> {
        unsupported(self.host(), self.lacks(), "list a pull request's checks")
    }

    /// The limit on requests, as of the last answer.
    fn quota(&self) -> Option<Quota> {
        None
    }
}

fn unsupported<'a, T: Send + 'a>(host: &str, why: &'static str, operation: &'static str) -> BoxFut<'a, Result<T, Error>> {
    let error = Error::Unsupported { host: host.to_owned(), operation, why };
    Box::pin(std::future::ready(Err(error)))
}

/// mek itself. Nothing yet: docs/cli.md names the endpoints it needs.
#[derive(Clone, Copy, Debug)]
pub struct Mek;

impl Backend for Mek {
    fn host(&self) -> &'static str {
        "mek"
    }

    fn lacks(&self) -> &'static str {
        "it has no API for reading yet. Its checks on a pull request are on GitHub: --host github.com"
    }
}

//! The git data mek keeps (#51, #183): one bare repository per repository under a root directory,
//! `<root>/<owner>/<name>.git`, brought up to date by fetching every branch and tag from its remote.
//!
//! The owner decided on 2026-12-18 (#184) that git data starts as bare repositories on a Fly volume,
//! served by `git` itself, so this runs the `git` binary. One process per fetch, never per file.
//!
//! **Every millisecond is attributed.** [`Fetched`] says how long each step took (creating the
//! repository, the fetch, reading the refs), measured on the [`Clock`] mek is given, so a slow mirror
//! shows where its time went.
//!
//! **The token stays out of sight.** It reaches git only through its environment, as an HTTP header
//! that git doesn't print, never in a URL, an argument or an error; [`Token`] has no readable `Debug`.
//!
//! **One writer per repository.** Two fetches into the same repository at once can fail on git's ref
//! locks; the caller runs one at a time per repository, as mek's worker does.
#![deny(clippy::arithmetic_side_effects)]

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use mek_core::clock::Clock;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

/// What is fetched: every branch and every tag, as they are on the remote. A ref the remote deleted
/// is deleted here too (`--prune`), and a force push is followed (`+`).
pub const REFSPECS: &[&str] = &["+refs/heads/*:refs/heads/*", "+refs/tags/*:refs/tags/*"];

/// GitHub's longest owner name.
const MAX_OWNER: usize = 39;
/// GitHub's longest repository name.
const MAX_REPO: usize = 100;

/// A repository's `owner/name`, checked so that it names exactly one directory under the root.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Name {
    owner: String,
    repo: String,
}

impl Name {
    /// Reads `owner/name` as GitHub writes it: ASCII letters, digits, `-`, `_` and `.`, neither part
    /// empty nor starting with `.`, within GitHub's lengths. Anything else, `..` or a `/` too many
    /// included, is `None`.
    #[must_use]
    pub fn parse(full_name: &str) -> Option<Name> {
        let (owner, repo) = full_name.split_once('/')?;
        let part = |text: &str, max: usize| {
            !text.is_empty()
                && text.len() <= max
                && !text.starts_with('.')
                && text.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        };
        (part(owner, MAX_OWNER) && part(repo, MAX_REPO)).then(|| Name { owner: owner.to_owned(), repo: repo.to_owned() })
    }

    /// `owner/name`.
    #[must_use]
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    /// The repository's place under a root: `<owner>/<name>.git`.
    fn relative(&self) -> PathBuf {
        Path::new(&self.owner).join(format!("{}.git", self.repo))
    }
}

/// A token that may read the remote, such as a GitHub App installation token.
pub struct Token(String);

impl Token {
    /// Wraps a token.
    #[must_use]
    pub fn new(token: String) -> Token {
        Token(token)
    }

    /// The header git sends with every request: GitHub takes an installation token as the password of
    /// the user `x-access-token`.
    fn header(&self) -> String {
        format!("Authorization: Basic {}", STANDARD.encode(format!("x-access-token:{}", self.0)))
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(..)")
    }
}

/// What went wrong. No variant quotes the token or the remote's URL, which can carry credentials.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// `git` couldn't be started.
    #[error("starting git for {what}: {source}")]
    Start {
        /// The step.
        what: &'static str,
        /// Why.
        source: std::io::Error,
    },
    /// `git` ended badly. `stderr` is git's own message, with the token never in it: git gets it as a
    /// header, which it doesn't print.
    #[error("git {what} failed ({status}): {stderr}")]
    Git {
        /// The step.
        what: &'static str,
        /// git's exit status.
        status: String,
        /// The end of what git wrote to stderr.
        stderr: String,
    },
    /// The repository's directory couldn't be made.
    #[error("creating {path}: {source}")]
    Dir {
        /// The directory.
        path: PathBuf,
        /// Why.
        source: std::io::Error,
    },
    /// `git for-each-ref` printed a line that isn't `<object> <ref>`.
    #[error("reading the refs: unexpected line {0:?}")]
    Refs(String),
}

/// A ref and the object it names.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ref {
    /// The full name, such as `refs/heads/main`.
    pub name: String,
    /// The object id, in hex.
    pub object: String,
}

/// What a fetch did, and how long each step took.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fetched {
    /// Whether the bare repository was created by this fetch.
    pub created: bool,
    /// Creating the repository, zero when it was there.
    pub init: Duration,
    /// The fetch itself: negotiation, the pack and the ref updates.
    pub fetch: Duration,
    /// Reading the refs afterwards.
    pub refs: Duration,
    /// Every branch and tag after the fetch, sorted by name.
    pub after: Vec<Ref>,
}

impl Fetched {
    /// The whole fetch, the sum of its steps.
    #[must_use]
    pub fn total(&self) -> Duration {
        self.init.saturating_add(self.fetch).saturating_add(self.refs)
    }
}

/// The bare repositories under one root.
#[derive(Clone, Debug)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    /// The repositories under `root`, which mek's settings name (a Fly volume in production).
    #[must_use]
    pub fn new(root: PathBuf) -> Store {
        Store { root }
    }

    /// Where `name`'s bare repository is, whether or not it exists yet.
    #[must_use]
    pub fn path(&self, name: &Name) -> PathBuf {
        self.root.join(name.relative())
    }

    /// Brings `name`'s repository up to date with `remote`, creating it first if there is none. Blocks
    /// for as long as git takes: call it off the async runtime.
    ///
    /// # Errors
    /// [`Error`]: git couldn't run or failed, or the directory couldn't be made. A fetch that failed
    /// leaves the refs as they were: git updates them only after the pack is in.
    pub fn fetch(&self, clock: &dyn Clock, name: &Name, remote: &str, token: Option<&Token>) -> Result<Fetched, Error> {
        let path = self.path(name);
        let created = !path.join("HEAD").is_file();
        let mut init = Duration::ZERO;
        if created {
            let start = clock.now();
            std::fs::create_dir_all(&path).map_err(|source| Error::Dir { path: path.clone(), source })?;
            run("init", git(&path).args(["init", "--bare", "--quiet"]))?;
            init = clock.now().saturating_duration_since(start);
        }
        let fetched = clock.now();
        let mut fetch = git(&path);
        if let Some(token) = token {
            // Read by git as `-c http.extraHeader=...`, but from the environment: not in `ps`.
            fetch.env("GIT_CONFIG_COUNT", "1").env("GIT_CONFIG_KEY_0", "http.extraHeader").env("GIT_CONFIG_VALUE_0", token.header());
        }
        fetch.args(["fetch", "--quiet", "--prune", "--no-write-fetch-head", "--", remote]).args(REFSPECS);
        run("fetch", &mut fetch)?;
        let listed = clock.now();
        let after = refs_at(&path)?;
        let end = clock.now();
        Ok(Fetched { created, init, fetch: listed.saturating_duration_since(fetched), refs: end.saturating_duration_since(listed), after })
    }

    /// `name`'s branches and tags, sorted by name; none if it has no repository yet.
    ///
    /// # Errors
    /// [`Error`] if git couldn't run or failed.
    pub fn refs(&self, name: &Name) -> Result<Vec<Ref>, Error> {
        let path = self.path(name);
        if !path.join("HEAD").is_file() {
            return Ok(Vec::new());
        }
        refs_at(&path)
    }
}

/// `git` in the bare repository at `path`, reading no configuration but the repository's own: no
/// system or user config, no prompt for a password.
fn git(path: &Path) -> Command {
    #[expect(clippy::disallowed_methods, reason = "the owner chose git itself for git data (#184); one process per fetch")]
    let mut command = Command::new("git");
    command
        .arg("--git-dir")
        .arg(path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_DIR")
        .stdin(Stdio::null());
    command
}

/// Runs `command`, which is step `what`; its output if it succeeded.
fn run(what: &'static str, command: &mut Command) -> Result<Output, Error> {
    let output = command.output().map_err(|source| Error::Start { what, source })?;
    if output.status.success() {
        return Ok(output);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    // The end says why; a long stderr is mostly progress.
    let tail: String = stderr.trim().chars().rev().take(2000).collect::<Vec<_>>().into_iter().rev().collect();
    Err(Error::Git { what, status: output.status.to_string(), stderr: tail })
}

fn refs_at(path: &Path) -> Result<Vec<Ref>, Error> {
    let output = run("for-each-ref", git(path).args(["for-each-ref", "--format=%(objectname) %(refname)", "refs/heads", "refs/tags"]))?;
    let text = String::from_utf8_lossy(&output.stdout);
    let mut refs = text
        .lines()
        .map(|line| match line.split_once(' ') {
            Some((object, name)) if !object.is_empty() && !name.is_empty() => Ok(Ref { name: name.to_owned(), object: object.to_owned() }),
            _ => Err(Error::Refs(line.to_owned())),
        })
        .collect::<Result<Vec<_>, _>>()?;
    refs.sort();
    Ok(refs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mek_core::clock::System;
    use mek_testkit::Scratch;

    /// A working repository at `dir` with one commit on `main`, as the remote.
    fn remote(dir: &Path) -> String {
        let work = |args: &[&str]| {
            let mut command = git(&dir.join(".git"));
            command.arg("--work-tree").arg(dir).args(args);
            command.env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@example.com");
            command.env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@example.com");
            run("test", &mut command).expect("git in the remote");
        };
        work(&["init", "--quiet", "--initial-branch=main"]);
        std::fs::write(dir.join("a.txt"), "one\n").expect("write");
        work(&["add", "a.txt"]);
        work(&["commit", "--quiet", "-m", "one"]);
        dir.to_str().expect("a UTF-8 path").to_owned()
    }

    fn commit(dir: &Path, message: &str) {
        let mut command = git(&dir.join(".git"));
        command.arg("--work-tree").arg(dir).args(["commit", "--quiet", "--allow-empty", "-m", message]);
        command.env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@example.com");
        command.env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@example.com");
        run("test", &mut command).expect("commit");
    }

    fn head(dir: &Path, rev: &str) -> String {
        let output = run("test", git(&dir.join(".git")).args(["rev-parse", rev])).expect("rev-parse");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    #[test]
    fn names_are_github_shaped_and_stay_under_the_root() {
        let name = Name::parse("tinkworks/mek").expect("a name");
        assert_eq!(name.full_name(), "tinkworks/mek");
        assert_eq!(Store::new(PathBuf::from("/data")).path(&name), Path::new("/data/tinkworks/mek.git"));
        assert!(Name::parse("a-b_c/d.e").is_some());
        for bad in ["", "mek", "/mek", "tinkworks/", "a/b/c", "../mek", "a/..", "a/.git", ".a/b", "a b/c", "a/b\0", "ä/b", "a/b\\c"] {
            assert!(Name::parse(bad).is_none(), "{bad:?}");
        }
        assert!(Name::parse(&format!("{}/x", "o".repeat(MAX_OWNER))).is_some());
        assert!(Name::parse(&format!("{}/x", "o".repeat(MAX_OWNER + 1))).is_none());
        assert!(Name::parse(&format!("o/{}", "r".repeat(MAX_REPO + 1))).is_none());
    }

    #[test]
    fn the_token_is_never_shown() {
        let token = Token::new("ghs_secret".to_owned());
        assert_eq!(format!("{token:?}"), "Token(..)");
        assert!(!token.header().contains("ghs_secret"), "only base64 of it, as HTTP basic auth");
    }

    #[test]
    fn a_first_fetch_creates_the_mirror_and_later_ones_follow_the_remote() {
        let scratch = Scratch::new("git-mirror");
        let source = scratch.join("remote");
        std::fs::create_dir(&source).expect("dir");
        let url = remote(&source);
        let store = Store::new(scratch.join("mirror"));
        let name = Name::parse("tinkworks/mek").expect("a name");
        assert_eq!(store.refs(&name).expect("none yet"), Vec::new());

        let first = store.fetch(&System, &name, &url, None).expect("first fetch");
        assert!(first.created);
        assert_eq!(first.after, vec![Ref { name: "refs/heads/main".to_owned(), object: head(&source, "HEAD") }]);
        assert_eq!(first.total(), first.init.saturating_add(first.fetch).saturating_add(first.refs));

        // A new commit, a tag, a branch that comes and goes, and a force push.
        commit(&source, "two");
        run("test", git(&source.join(".git")).args(["tag", "v1"])).expect("tag");
        run("test", git(&source.join(".git")).args(["branch", "topic"])).expect("branch");
        let second = store.fetch(&System, &name, &url, None).expect("second fetch");
        assert!(!second.created);
        assert_eq!(second.init, Duration::ZERO);
        let names: Vec<&str> = second.after.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["refs/heads/main", "refs/heads/topic", "refs/tags/v1"]);

        run("test", git(&source.join(".git")).args(["branch", "-D", "topic"])).expect("delete");
        run("test", git(&source.join(".git")).args(["update-ref", "refs/heads/main", "HEAD~1"])).expect("rewind");
        let third = store.fetch(&System, &name, &url, None).expect("third fetch");
        let main = third.after.iter().find(|r| r.name == "refs/heads/main").expect("main");
        assert_eq!(main.object, head(&source, "refs/heads/main"), "a force push is followed");
        assert!(third.after.iter().all(|r| r.name != "refs/heads/topic"), "a deleted branch is pruned");
        assert_eq!(store.refs(&name).expect("refs"), third.after);
    }

    #[test]
    fn a_failed_fetch_says_which_step_and_keeps_the_refs() {
        let scratch = Scratch::new("git-mirror-fail");
        let source = scratch.join("remote");
        std::fs::create_dir(&source).expect("dir");
        let url = remote(&source);
        let store = Store::new(scratch.join("mirror"));
        let name = Name::parse("o/r").expect("a name");
        let before = store.fetch(&System, &name, &url, None).expect("fetch").after;
        let missing = scratch.join("nothing-here");
        let token = Token::new("ghs_secret".to_owned());
        let err = store.fetch(&System, &name, missing.to_str().expect("UTF-8"), Some(&token)).expect_err("no remote");
        assert!(matches!(err, Error::Git { what: "fetch", .. }), "{err}");
        assert!(!err.to_string().contains("ghs_secret"));
        assert_eq!(store.refs(&name).expect("refs"), before);
    }
}

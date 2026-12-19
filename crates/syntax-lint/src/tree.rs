//! A tree of files: which to read, every core at once, and an answer kept under the hash of a file's bytes.
//!
//! What a file's ancestors in the module tree allow (an `#![allow]` in `tests.rs` covers `tests/ported.rs`) is read from
//! those files, which a run over one file still finds on disk.
//!
//! A file whose bytes are the ones a [`Cache`] has seen, under the same [`Config`], is not parsed again: its
//! findings come from the cache. The key is the SHA-256 of the bytes and of the config, so a changed threshold or
//! another set of lints is a miss, and so is any edit. Nothing here reads the clock.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use ring::digest;
use serde::{Deserialize, Serialize};

use crate::{Analysis, Config, Finding, ParseError, Suppression, analyze};

/// Findings by the hash of what produced them.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Cache {
    answers: BTreeMap<String, Analysis>,
}

impl Cache {
    /// The cache a file holds; an empty one when the file is missing or isn't one (a cache is only ever a shortcut).
    #[must_use]
    pub fn load(path: &Path) -> Cache {
        fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }

    /// Write it to `path`.
    ///
    /// # Errors
    ///
    /// When the file can't be written.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        fs::write(path, serde_json::to_vec(self).map_err(io::Error::other)?)
    }

    /// How many answers it holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.answers.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.answers.is_empty()
    }
}

/// What a run found, file by file.
#[derive(Debug, Default)]
pub struct Report {
    /// Each file with findings, in path order.
    pub findings: Vec<(PathBuf, Vec<Finding>)>,
    /// Files that didn't parse. Clippy stops at the compiler's error for these, so they are not findings.
    pub unparsed: Vec<(PathBuf, ParseError)>,
    /// Files checked.
    pub files: usize,
    /// Of those, the files that were parsed and not answered from the cache.
    pub parsed: usize,
}

/// The `.rs` files under each of `roots` (a root that is a file is itself), in path order. A directory named `target`
/// or starting with `.` is not entered, nor is a symlink followed.
///
/// # Errors
///
/// When a directory can't be read.
pub fn rust_files(roots: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut stack: Vec<PathBuf> = roots.to_vec();
    while let Some(path) = stack.pop() {
        let meta = fs::symlink_metadata(&path)?;
        if meta.is_dir() {
            for entry in fs::read_dir(&path)? {
                let entry = entry?;
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if entry.file_type()?.is_dir() && (name == "target" || name.starts_with('.')) {
                    continue;
                }
                stack.push(entry.path());
            }
        } else if meta.is_file() && path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// The key of a file's answer: its bytes, then the config.
fn key(bytes: &[u8], config: &Config) -> String {
    let mut ctx = digest::Context::new(&digest::SHA256);
    ctx.update(bytes);
    // `Config` serializes the same way every time, so the same settings are the same key.
    ctx.update(serde_json::to_string(config).unwrap_or_default().as_bytes());
    ctx.finish().as_ref().iter().fold(String::new(), |mut hex, b| {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
        hex
    })
}

/// Check `files` on `threads` threads, each file answered from `cache` when its bytes were seen, and add what was
/// parsed to it.
///
/// # Errors
///
/// When a file can't be read.
pub fn check_files(files: &[PathBuf], config: &Config, cache: &mut Cache, threads: usize) -> io::Result<Report> {
    let next = AtomicUsize::new(0);
    let shared = Mutex::new(&mut *cache);
    let out: Mutex<Vec<(usize, Outcome)>> = Mutex::new(Vec::new());
    let failure: Mutex<Option<io::Error>> = Mutex::new(None);

    std::thread::scope(|scope| {
        for _ in 0..threads.clamp(1, files.len().max(1)) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = files.get(i) else { break };
                    match check_one(path, config, &shared) {
                        Ok(outcome) => out.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((i, outcome)),
                        Err(e) => {
                            *failure.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(e);
                            break;
                        }
                    }
                }
            });
        }
    });

    if let Some(e) = failure.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner) {
        return Err(e);
    }
    let mut outcomes = out.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner);
    outcomes.sort_by_key(|(i, _)| *i);
    let mut report = Report { files: files.len(), ..Report::default() };
    for (i, outcome) in outcomes {
        let path = files[i].clone();
        report.parsed += usize::from(outcome.parsed);
        match outcome.answer {
            Ok(analysis) if analysis.findings.is_empty() => {}
            Ok(analysis) => {
                let mut found = analysis.findings;
                if !config.ignore_suppressions {
                    let (allowed, file_is_test) = inherited(&path, config, &shared, &mut report.parsed)?;
                    found.retain(|f| !allowed.iter().any(|s| s.lint == f.lint && (!s.test_only || f.in_test || file_is_test)));
                }
                if !found.is_empty() {
                    report.findings.push((path, found));
                }
            }
            Err(e) => report.unparsed.push((path, e)),
        }
    }
    Ok(report)
}

struct Outcome {
    answer: Result<Analysis, ParseError>,
    parsed: bool,
}

fn check_one(path: &Path, config: &Config, cache: &Mutex<&mut Cache>) -> io::Result<Outcome> {
    let bytes = fs::read(path)?;
    let key = key(&bytes, config);
    if let Some(found) = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner).answers.get(&key) {
        return Ok(Outcome { answer: Ok(found.clone()), parsed: false });
    }
    let Ok(source) = String::from_utf8(bytes) else {
        return Ok(Outcome { answer: Err(ParseError { line: 0, message: "not UTF-8".to_owned() }), parsed: false });
    };
    let answer = analyze(&source, config);
    if let Ok(found) = &answer {
        cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner).answers.insert(key, found.clone());
    }
    Ok(Outcome { answer, parsed: true })
}

/// The module files above `path`, nearest first, each with the declaration of the module below it, by the paths
/// rustc looks at: `a/b.rs` is `mod b;` in `a.rs` or `a/mod.rs`; `a/mod.rs` is `mod a;` in `a.rs`'s directory's
/// module file; and `lib.rs`, `main.rs` or a file with no parent are roots.
fn module_parents(path: &Path) -> Vec<(PathBuf, String)> {
    let mut chain = Vec::new();
    let mut current = path.to_path_buf();
    // Bounded: a path has finitely many components.
    for _ in 0..path.components().count() {
        let Some(stem) = current.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else { break };
        let Some(dir) = current.parent() else { break };
        // The module's name and the directory its module file sits in.
        let (name, above): (String, &Path) = if stem == "mod" {
            match (dir.file_name().and_then(|n| n.to_str()), dir.parent()) {
                (Some(n), Some(up)) => (n.to_owned(), up),
                _ => break,
            }
        } else if matches!(stem.as_str(), "lib" | "main") {
            break;
        } else {
            (stem, dir)
        };
        // Candidates for the file declaring it: a sibling of the directory, `mod.rs` in it, or the crate root.
        let mut candidates = vec![above.with_extension("rs"), above.join("mod.rs"), above.join("lib.rs"), above.join("main.rs")];
        candidates.retain(|c| c != &current && c.is_file());
        // `above.with_extension("rs")` is `src.rs` for `src`, which is not a parent: only a file named like the directory.
        let Some(parent) = candidates.into_iter().next() else { break };
        chain.push((parent.clone(), name));
        current = parent;
    }
    chain
}

/// What the files above `path` allow of `path`'s findings: their inner attributes and the attributes of the `mod`
/// lines that lead down to it. Adds the files it had to parse to `parsed`.
fn inherited(path: &Path, config: &Config, cache: &Mutex<&mut Cache>, parsed: &mut usize) -> io::Result<(Vec<Suppression>, bool)> {
    let mut allowed = Vec::new();
    let mut test = false;
    for (parent, name) in module_parents(path) {
        let outcome = check_one(&parent, config, cache)?;
        *parsed += usize::from(outcome.parsed);
        let Ok(analysis) = outcome.answer else { break };
        allowed.extend(analysis.inner);
        if let Some(decl) = analysis.modules.iter().find(|m| m.name == name) {
            allowed.extend(decl.suppressions.iter().copied());
            test |= decl.test;
        }
    }
    Ok((allowed, test))
}

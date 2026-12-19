//! A directory of Rust files: find them, lint the ones the cache doesn't know, on every core.

use crate::{Cache, Config, Finding, lint_source_in};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// What a run found and how much of it was new work.
#[derive(Debug, Default)]
pub struct Report {
    pub files: usize,
    /// Files answered from the cache.
    pub hits: usize,
    /// Files that couldn't be read as UTF-8 text.
    pub unreadable: usize,
    /// Path (relative to the root) and finding, in path then source order.
    pub findings: Vec<(String, Finding)>,
}

/// A file's cache key, its findings and whether they came from the cache.\ntype Answer = (String, Vec<Finding>, bool);\n\n/// Directories no Rust source worth linting is in.
const SKIPPED: &[&str] = &["target", "node_modules", "vendor"];

/// Every `.rs` file under `root`, sorted, without `target/` and hidden directories.
fn rust_files(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            if !name.starts_with('.') && !SKIPPED.contains(&&*name) {
                rust_files(&path, out);
            }
        } else if kind.is_file() && name.ends_with(".rs") {
            out.push(path);
        }
    }
}

/// Which lint levels apply to each directory: those of the nearest `Cargo.toml` above it, as
/// cargo resolves them (`[lints] workspace = true` takes the root's table; no `[lints]` takes
/// clippy's defaults). A directory in another workspace, or one the root excludes, has none.
struct Packages {
    root: PathBuf,
    workspace: Config,
    excluded: Vec<PathBuf>,
    configs: Vec<Config>,
    by_dir: HashMap<PathBuf, Option<usize>>,
}

impl Packages {
    fn new(root: &Path, base: &Config) -> Packages {
        let mut workspace = base.clone();
        let mut excluded = Vec::new();
        if let Ok(text) = std::fs::read_to_string(root.join("Cargo.toml")) {
            // A manifest that doesn't parse leaves the defaults; cargo would refuse it first.
            let _ = workspace.apply_manifest(&text, true);
            let doc = text.parse::<toml::Table>().unwrap_or_default();
            let names = doc.get("workspace").and_then(|w| w.get("exclude")).and_then(toml::Value::as_array);
            excluded = names.into_iter().flatten().filter_map(toml::Value::as_str).map(|d| root.join(d)).collect();
        }
        Packages { root: root.to_path_buf(), workspace, excluded, configs: Vec::new(), by_dir: HashMap::new() }
    }

    fn of(&mut self, dir: &Path) -> Option<usize> {
        if let Some(&known) = self.by_dir.get(dir) {
            return known;
        }
        let found = self.resolve(dir);
        self.by_dir.insert(dir.to_path_buf(), found);
        found
    }

    fn resolve(&mut self, dir: &Path) -> Option<usize> {
        if self.excluded.iter().any(|e| dir.starts_with(e)) {
            return None;
        }
        let manifest = dir.join("Cargo.toml");
        if let Ok(text) = std::fs::read_to_string(&manifest) {
            let doc = text.parse::<toml::Table>().unwrap_or_default();
            let own_workspace = dir != self.root && doc.contains_key("workspace");
            if own_workspace {
                return None;
            }
            let inherits = doc.get("lints").and_then(|l| l.get("workspace")).and_then(toml::Value::as_bool) == Some(true);
            let mut config = if inherits || dir == self.root { self.workspace.clone() } else { Config::default() };
            if !inherits && dir != self.root {
                let _ = config.apply_manifest(&text, false);
            }
            for root_file in ["src/lib.rs", "src/main.rs"] {
                if let Ok(source) = std::fs::read_to_string(dir.join(root_file)) {
                    config.allow_from_crate_root(&source);
                }
            }
            let at = self.configs.iter().position(|c| *c == config).unwrap_or_else(|| {
                self.configs.push(config);
                self.configs.len() - 1
            });
            return Some(at);
        }
        if dir == self.root {
            return Some(0);
        }
        self.of(dir.parent()?)
    }
}

/// A file's cache key, its findings and whether they came from the cache.
type Answer = (String, Vec<Finding>, bool);

/// A file under a `tests` directory, or named `tests.rs`: compiled only for tests.
fn test_file(path: &Path) -> bool {
    path.components().any(|c| c.as_os_str() == "tests") || path.file_name().is_some_and(|n| n == "tests.rs")
}

/// Lint every Rust file under `root` with `threads` workers, reading and filling `cache`. The
/// levels are those of each file's package; `base` is what a manifest's tables are applied to.
#[must_use]
pub fn lint_tree(root: &Path, base: &Config, cache: &mut Cache, threads: usize) -> Report {
    let mut found_files = Vec::new();
    rust_files(root, &mut found_files);
    found_files.sort();
    let mut packages = Packages::new(root, base);
    packages.configs.push(packages.workspace.clone());
    let mut files = Vec::new();
    for path in found_files {
        let at = path.parent().and_then(|d| packages.of(d));
        if let Some(at) = at {
            files.push((path, at));
        }
    }
    let configs = &packages.configs;
    let next = AtomicUsize::new(0);
    let known = &*cache;
    let mut done: Vec<(usize, Option<Answer>)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads.max(1))
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some((path, at)) = files.get(i) else { break };
                        let config = &configs[*at];
                        let answer = std::fs::read(path).ok().and_then(|bytes| {
                            let key = Cache::key(config, &bytes);
                            // A file's test-ness is its path's: part of the answer, so of the key.
                            let key = if test_file(path) { format!("t{key}") } else { key };
                            if let Some(found) = known.get(&key) {
                                return Some((key, found.to_vec(), true));
                            }
                            let text = String::from_utf8(bytes).ok()?;
                            Some((key, lint_source_in(&text, config, test_file(path)), false))
                        });
                        mine.push((i, answer));
                    }
                    mine
                })
            })
            .collect();
        workers.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
    });
    done.sort_by_key(|(i, _)| *i);
    let mut report = Report { files: files.len(), ..Report::default() };
    for (i, answer) in done {
        let Some((key, found, hit)) = answer else {
            report.unreadable += 1;
            continue;
        };
        report.hits += usize::from(hit);
        let path = &files[i].0;
        let shown = path.strip_prefix(root).unwrap_or(path).to_string_lossy().into_owned();
        report.findings.extend(found.iter().cloned().map(|f| (shown.clone(), f)));
        if !hit {
            cache.insert(key, found);
        }
    }
    report
}

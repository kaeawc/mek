//! `lint_tree` on a small workspace: which levels each package gets, what is skipped, what the
//! cache answers.

use lintproto::{Cache, Config, Lint, lint_tree};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// A directory under the system temp directory, removed on drop. Its name starts with the
/// prefix the repository's leak check looks for.
struct Dir(PathBuf);

impl Dir {
    #[expect(clippy::disallowed_methods, reason = "the one place these tests' temp directory comes from")]
    fn new() -> Dir {
        static N: AtomicU32 = AtomicU32::new(0);
        let name = format!("mek-test-lintproto-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path).expect("a temp directory");
        Dir(path)
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
        std::fs::write(path, text).expect("a file");
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const ROOT: &str = "[workspace]\nmembers = [\"a\", \"b\"]\nexclude = [\"skipped\"]\n[workspace.lints.clippy]\nunwrap_used = \"warn\"\ndbg_macro = \"deny\"\n";
const UNWRAP: &str = "pub fn f(o: Option<u8>) -> u8 { o.unwrap() }\n";

fn workspace() -> Dir {
    let d = Dir::new();
    d.write("Cargo.toml", ROOT);
    d.write("a/Cargo.toml", "[package]\nname = \"a\"\n[lints]\nworkspace = true\n");
    d.write("a/src/lib.rs", &format!("#![cfg_attr(test, allow(clippy::unwrap_used))]\nmod t;\n{UNWRAP}"));
    d.write("a/src/t.rs", &format!("#[cfg(test)]\nmod tests {{\n{UNWRAP}}}\n"));
    d.write("a/tests/it.rs", UNWRAP);
    d.write("b/Cargo.toml", "[package]\nname = \"b\"\n[lints.clippy]\nunwrap_used = \"allow\"\n");
    d.write("b/src/lib.rs", UNWRAP);
    d.write("skipped/src/lib.rs", UNWRAP);
    d.write("other/Cargo.toml", "[package]\nname = \"c\"\n[workspace]\n");
    d.write("other/src/lib.rs", UNWRAP);
    d.write("target/debug/x.rs", UNWRAP);
    d
}

#[test]
fn each_package_gets_its_own_levels_and_other_workspaces_are_skipped() {
    let d = workspace();
    let report = lint_tree(d.path(), &Config::default(), &mut Cache::default(), 2);
    let shown: Vec<_> = report.findings.iter().map(|(p, f)| (p.as_str(), f.lint, f.line)).collect();
    // a/src/lib.rs line 3 only: the cfg_attr and the tests file are test code, b allows it,
    // `skipped` is excluded, `other` is its own workspace and `target` is never read.
    assert_eq!(shown, [("a/src/lib.rs", Lint::UnwrapUsed, 3)]);
    assert_eq!(report.files, 4);
}

#[test]
fn a_second_run_answers_every_file_from_the_cache_and_a_changed_file_alone_is_linted() {
    let d = workspace();
    let mut cache = Cache::default();
    let first = lint_tree(d.path(), &Config::default(), &mut cache, 3);
    assert_eq!(first.hits, 0);
    let again = lint_tree(d.path(), &Config::default(), &mut cache, 1);
    assert_eq!((again.hits, again.files), (4, 4));
    assert_eq!(again.findings, first.findings);
    d.write("a/src/lib.rs", &format!("#![cfg_attr(test, allow(clippy::unwrap_used))]\nmod t;\n{UNWRAP}pub fn g() {{ dbg!(1); }}\n"));
    let changed = lint_tree(d.path(), &Config::default(), &mut cache, 1);
    assert_eq!(changed.hits, 3);
    assert_eq!(changed.findings.len(), 2);
}

#[test]
fn a_change_to_the_crate_root_s_allows_lints_the_crate_again() {
    let d = workspace();
    let mut cache = Cache::default();
    let _ = lint_tree(d.path(), &Config::default(), &mut cache, 1);
    d.write("a/src/lib.rs", &format!("mod t;\n{UNWRAP}"));
    let again = lint_tree(d.path(), &Config::default(), &mut cache, 1);
    // Only b's file is unchanged: the root's allow was part of a's other files' answers.
    assert_eq!(again.hits, 1);
    assert_eq!(again.findings.len(), 3);
}

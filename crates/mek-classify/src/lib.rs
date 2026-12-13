//! Maps a change to the CI jobs it needs and lists each job's inputs.
//!
//! - [`rules`]: which jobs a path needs, the rules of `ci-verdict.toml`, which CI's jobs plan from.
//! - [`event`]: what a CI event runs (`EVENT=… scripts/ci/verdict.sh plan`).
//! - [`inputs`]: each job's input set: the tracked paths a change to which runs it, the set a result
//!   cache key hashes.
//! - [`reads`]: files code reads from the checkout, and the audit that fails when a change to one
//!   could skip the job that runs its reader.
//! - [`trace`]: the files tests really read, from an strace log of a run, checked against those.

pub mod event;
pub mod git;
pub mod reads;
pub mod rules;
pub mod trace;

use rules::{Formal, formal, not_rust};
use std::path::Path;

/// Every `(job, path)`: `path` is an input of `job`. Jobs are `rust`, `tla`, `loom` and
/// `kani:<crate>`; a path may be an input of several.
pub fn inputs(root: &Path, tracked: &[String]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for path in tracked {
        if !not_rust(path) {
            out.push(("rust".to_owned(), path.clone()));
        }
        let mut jobs: Vec<Formal> = formal(root, path);
        jobs.sort();
        jobs.dedup();
        for job in jobs {
            let name = match job {
                Formal::Tla => "tla".to_owned(),
                Formal::Loom => "loom".to_owned(),
                Formal::Kani(c) => format!("kani:{c}"),
            };
            out.push((name, path.clone()));
        }
    }
    out.sort();
    out
}

/// Every read in the checkout at `root` (scanned and declared) and the audit's findings. Only
/// sources a change to which runs the Rust jobs are scanned: the audit is about the code those
/// jobs run, and code built elsewhere (a skill's template, say) is not, nor would its change rerun this.
#[expect(clippy::case_sensitive_file_extension_comparisons, reason = "a Rust source is `*.rs`, as cargo names them")]
pub fn audit_checkout(root: &Path) -> Result<(Vec<reads::Read>, Vec<reads::Finding>), String> {
    let tracked = git::tracked(root)?;
    let mut all = Vec::new();
    for source in tracked.iter().filter(|p| p.ends_with(".rs") && !not_rust(p)) {
        let Ok(bytes) = std::fs::read(root.join(source)) else { continue };
        all.extend(reads::scan(source, reads::crate_of(source, &tracked), &String::from_utf8_lossy(&bytes)));
    }
    let text = std::fs::read_to_string(root.join(reads::DECLARED)).unwrap_or_default();
    all.extend(reads::declared(&text));
    let findings = reads::audit(&all, &tracked, &reads::accepted(&text));
    Ok((all, findings))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_root() -> std::path::PathBuf {
        let dir = std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
        std::path::absolute(Path::new(&dir).join("../..")).expect("an absolute root")
    }

    /// Every file a test in this repository reads from the checkout reruns the Rust jobs when it
    /// changes. A failure names the reader and the path: make the path run the Rust jobs (in
    /// `ci-verdict.toml`), or read something else.
    #[test]
    fn no_read_in_this_repository_can_be_skipped() {
        let (all, findings) = audit_checkout(&repo_root()).unwrap_or_else(|e| panic!("{e}"));
        let has = |path: &str| all.iter().any(|r| r.input == reads::Input::Path(path.to_owned()));
        assert!(has("docs/hosting.md") && has("ci/tools.txt"), "the scan found e2e's repo_file reads: {all:?}");
        assert!(has("fly.toml") && has(".github/workflows"), "and the hosting and fork checks' reads: {all:?}");
        let shown: Vec<String> = findings.iter().map(|f| format!("{}:{} reads {}", f.read.source, f.read.line, f.path)).collect();
        assert!(shown.is_empty(), "a change to these skips the job that runs their reader:\n{}", shown.join("\n"));
    }

    #[test]
    fn inputs_follow_the_rules() {
        let tracked: Vec<String> =
            ["Cargo.lock", "crates/mek-core/src/quota.rs", "docs/ci.md", "docs/verification/JobLease.cfg"].map(str::to_owned).into();
        let got = inputs(&repo_root(), &tracked);
        let want = [
            ("loom", "Cargo.lock"),
            ("loom", "crates/mek-core/src/quota.rs"),
            ("rust", "Cargo.lock"),
            ("rust", "crates/mek-core/src/quota.rs"),
            ("tla", "docs/verification/JobLease.cfg"),
        ]
        .map(|(j, p)| (j.to_owned(), p.to_owned()));
        assert_eq!(got, want);
    }

    /// Every tracked file has a rule in ci-verdict.toml: it is strict, so CI would fail a change to
    /// one without, and a change to the config checks them all.
    #[test]
    fn every_tracked_path_has_a_rule() {
        let tracked = git::tracked(&repo_root()).unwrap_or_else(|e| panic!("{e}"));
        let missing: Vec<&String> = tracked.iter().filter(|p| *p != "ci-verdict.toml" && !rules::has_rule(p)).collect();
        assert!(missing.is_empty(), "no rule in ci-verdict.toml for: {missing:?}");
    }
}

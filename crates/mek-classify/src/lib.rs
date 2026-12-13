//! Maps a change to the CI jobs it needs and lists each job's inputs (#107).
//!
//! - [`rules`]: which jobs a path needs, the rules of `scripts/ci/changes.sh` (which CI still runs
//!   as each job's first step; a test keeps the two in step).
//! - [`event`]: what a CI event runs (`EVENT=… changes.sh`).
//! - [`inputs`]: each job's input set: the tracked paths a change to which runs it, the set a result
//!   cache key hashes (#105).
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
    /// `rules.rs` and `scripts/ci/changes.sh`), or read something else.
    #[test]
    fn no_read_in_this_repository_can_be_skipped() {
        let (all, findings) = audit_checkout(&repo_root()).unwrap_or_else(|e| panic!("{e}"));
        let has = |path: &str| all.iter().any(|r| r.input == reads::Input::Path(path.to_owned()));
        assert!(has("docs/benchmarks.md") && has("ci/tools.txt"), "the scan found e2e's repo_file reads: {all:?}");
        assert!(has(".github/workflows/web.yml"), "the scan expanded the BUN_VERSION loop: {all:?}"); // strip:web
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

    /// The Rust rules decide every tracked path (and a few that aren't there) as `changes.sh`
    /// does: one bash process runs its `not_rust` and `formal` functions over the list.
    #[cfg(unix)]
    #[test]
    fn rules_agree_with_changes_sh_on_every_tracked_path() {
        let root = repo_root();
        let mut paths = git::tracked(&root).unwrap_or_else(|e| panic!("{e}"));
        paths.extend(
            ["docs/new.md", "NEW.md", ".github/new.md", "LICENSE-X", "crates/x/src/a.rs", ".github/workflows/new.yml"].map(str::to_owned),
        );
        paths.push("web/new.ts".to_owned()); // strip:web
        paths.push(".bazelnew".to_owned()); // strip:bazel
        let script = repo_root().join("scripts/ci/changes.sh");
        let text = std::fs::read_to_string(&script).expect("read changes.sh");
        let body = |name: &str| {
            let start = text.find(&format!("\n{name}() {{\n")).unwrap_or_else(|| panic!("changes.sh has {name}()"));
            let end = start + text[start..].find("\n}\n").expect("the function ends");
            text[start..end + 3].to_owned()
        };
        let program = format!(
            "{}{}{}\nwhile IFS= read -r p; do\n  if not_rust \"$p\"; then r=skip; else r=rust; fi\n  printf '%s\\t%s\\t%s\\n' \"$p\" \"$r\" \"$(formal \"$p\" | paste -sd' ' -)\"\ndone\n",
            body("not_rust"),
            body("kani_crates"),
            body("formal"),
        );
        let stdin = paths.join("\n") + "\n";
        #[expect(clippy::disallowed_methods, reason = "runs changes.sh itself, once, to compare with the port")]
        let mut child = std::process::Command::new("bash")
            .args(["-c", &program])
            .current_dir(&root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("run bash");
        {
            use std::io::Write as _;
            child.stdin.take().expect("stdin").write_all(stdin.as_bytes()).expect("write paths");
        }
        let out = child.wait_with_output().expect("bash finishes");
        assert!(out.status.success(), "bash failed: {}", String::from_utf8_lossy(&out.stderr));
        let mut diffs = Vec::new();
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let mut f = line.split('\t');
            let (p, sh_rust, sh_formal) = (f.next().unwrap_or(""), f.next().unwrap_or(""), f.next().unwrap_or(""));
            let rs_rust = if not_rust(p) { "skip" } else { "rust" };
            let rs_formal = formal(&root, p)
                .into_iter()
                .map(|f| match f {
                    Formal::Tla => "tla".to_owned(),
                    Formal::Loom => "loom".to_owned(),
                    Formal::Kani(c) => format!("kani:{c}"),
                })
                .collect::<Vec<_>>()
                .join(" ");
            if (sh_rust, sh_formal) != (rs_rust, rs_formal.as_str()) {
                diffs.push(format!("{p}: changes.sh {sh_rust} [{sh_formal}], mek-classify {rs_rust} [{rs_formal}]"));
            }
        }
        assert_eq!(String::from_utf8_lossy(&out.stdout).lines().count(), paths.len(), "one line per path");
        assert!(diffs.is_empty(), "the rules disagree:\n{}", diffs.join("\n"));
    }
}

//! Finding the first error in a job's log.

use crate::text::Text;
use serde::Serialize;

/// The most lines shown of an error.
const LINES: usize = 12;

/// And the most bytes: one line can be a whole minified file. The start has the error.
const BYTES: usize = 3 << 10;

/// The first thing that went wrong in a run: the end of a search, so that nobody has to read the log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstError {
    pub job_id: u64,
    pub job: Text,
    pub step: Option<Text>,
    /// Lines of the log, from the first that looks like an error.
    pub log: Text,
}

/// The lines about the first error in a failed job's log.
///
/// GitHub marks the line where a step ended with `##[error]`, but that mostly says no more than
/// "Process completed with exit code 1". So mek takes that step's output, and in it the first line that
/// looks like an error of a compiler, a test or a script; if there is none, the step's last lines.
pub(crate) fn first_error(log: &Text) -> Text {
    let lines: Vec<&str> = log.as_str().lines().collect();
    let step = match lines.iter().position(|line| line.starts_with("##[error]")) {
        Some(mark) => {
            let start = lines[..mark].iter().rposition(|line| line.starts_with("##[group]Run ")).map_or(0, |at| at.saturating_add(1));
            &lines[start..=mark]
        }
        // Not marked, so it could be in any step.
        None => &lines[..],
    };
    let from = step.iter().position(|line| looks_like_an_error(line)).unwrap_or(step.len().saturating_sub(LINES));
    let to = step.len().min(from.saturating_add(LINES));
    let shown: Vec<&str> = step[from..to].iter().map(|line| line.strip_prefix("##[error]").unwrap_or(line).trim_end()).collect();
    Text::block(shown.join("\n").trim_matches('\n')).head(BYTES)
}

fn looks_like_an_error(line: &str) -> bool {
    const STARTS: &[&str] = &[
        "--- fail",
        "assertionerror",
        "error ",
        "error:",
        "error[",
        "fail ",
        "fail:",
        "failed ",
        "fatal error",
        "fatal:",
        "panic:",
        "traceback (most recent call last)",
    ];
    const INSIDE: &[&str] = &[" error ts", " panicked at ", ": error: ", ": fatal error: "];
    let line = line
        .strip_prefix("##[error]")
        .map_or(line, |message| if message.starts_with("Process completed with exit code") { "" } else { "error:" });
    let line = line.trim_start().to_lowercase();
    STARTS.iter().any(|s| line.starts_with(s)) || INSIDE.iter().any(|s| line.contains(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(log: &str) -> String {
        first_error(&Text::block(log)).as_str().to_owned()
    }

    #[test]
    fn the_compilers_error_is_shown_and_not_the_exit_code() {
        let log = "##[group]Run echo error: not this step\nerror: ignored\n##[endgroup]\n\
                   ##[group]Run cargo test\ncargo test\n##[endgroup]\n   Compiling mek v0.1.0\nerror[E0308]: mismatched types\n --> src/lib.rs:3:5\n\
                   error: could not compile\n##[error]Process completed with exit code 101.\n##[group]Run post\nerror: later\n";
        assert_eq!(
            first(log),
            "error[E0308]: mismatched types\n --> src/lib.rs:3:5\nerror: could not compile\nProcess completed with exit code 101."
        );
    }

    #[test]
    fn errors_of_many_tools_are_recognized() {
        for line in [
            "        FAIL [   0.007s] mek-core clock::tests::now",
            "thread 'main' (7) panicked at src/main.rs:1:1:",
            "src/a.c:3:5: error: expected ';'",
            "src/a.ts(3,5): error TS2322: no",
            "--- FAIL: TestX (0.00s)",
            "Error: no such file",
            "fatal: not a git repository",
            "##[error]Unable to resolve action",
        ] {
            assert!(looks_like_an_error(line), "{line}");
        }
        for line in
            ["0 errors", "test error_is_shown ... ok", "errors.rs", "##[error]Process completed with exit code 1.", "no failures", ""]
        {
            assert!(!looks_like_an_error(line), "{line}");
        }
    }

    #[test]
    fn without_a_known_error_the_steps_last_lines_are_shown() {
        let body: String = (0..30).map(|n| format!("line {n}\n")).collect();
        let shown = first(&format!("##[group]Run make\n{body}##[error]Process completed with exit code 2.\nafter\n"));
        let lines: Vec<&str> = shown.lines().collect();
        assert_eq!((lines.len(), lines[0], lines[11]), (12, "line 19", "Process completed with exit code 2."));
        assert_eq!(first("just\nthis\n"), "just\nthis");
        assert_eq!(first(""), "");
        let long = first(&format!("error: {}", "x".repeat(100_000)));
        assert!(long.starts_with("error: x") && long.len() <= BYTES + '…'.len_utf8());
    }

    #[test]
    fn without_a_mark_every_step_is_searched() {
        assert_eq!(first("error: e\n##[group]Run x"), "error: e\n##[group]Run x");
    }

    mod props {
        use super::*;
        use tear_pbt::prelude::*;
        use tear_pbt::property;

        #[test]
        fn what_is_shown_is_short_and_from_the_log() {
            let line = gens::constant_from(vec![
                "##[group]Run x",
                "##[endgroup]",
                "##[error]Process completed with exit code 1.",
                "##[error]bad",
                "error: e",
                "ok",
                "",
            ]);
            property(gens::vec(line, 0..=40), |_cx, lines: Vec<&str>| {
                let log = lines.join("\n");
                let shown = first(&log);
                prop_assert!(shown.lines().count() <= LINES);
                prop_assert!(log.replace("##[error]", "").contains(&shown));
                prop_assert!(!shown.is_empty() || !lines.iter().any(|l| looks_like_an_error(l)));
            })
            .check();
        }
    }
}

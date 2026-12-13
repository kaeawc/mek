//! What mek says about a change to the `Cargo.lock` at a repository's root.
//!
//! Both versions can be written by anyone who can open a pull request. So there are limits on their
//! size, on the length of a line and on the time to judge them, what the judge says is shown as plain text, and whatever can't
//! be judged is red.

use crate::api::{Error, File};
use lock_rules::{Kind, Lock};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Semaphore, oneshot};

/// The longest `Cargo.lock` mek judges. lock-rules' work can grow with the square of the number of
/// packages (kaeawc/lock-rules#32): the worst of this size took 1.7 s on an Apple M3 Max, and one of 1.2 MB
/// 5 s. rust-build's two have 76 and 145 KB (2026-12-13).
pub(crate) const MAX_LOCK: usize = 512 << 10;

/// The longest line. rust-build's longest has 134 bytes.
const MAX_LINE: usize = 1_000;

/// How long judging may take. A real `Cargo.lock` takes milliseconds.
const TIME_LIMIT: Duration = Duration::from_secs(10);

/// GitHub takes 65,535 characters in a summary. These leave room for the fixed text.
const MAX_FINDINGS: usize = 50_000;
const MAX_FINDING: usize = 1_000;

/// How GitHub shows a check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conclusion {
    Success,
    /// Grey: mek has no opinion.
    Neutral,
    Failure,
}

impl Conclusion {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Conclusion::Success => "success",
            Conclusion::Neutral => "neutral",
            Conclusion::Failure => "failure",
        }
    }
}

/// What the check says. The title never has a word from the pull request in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Verdict {
    pub(crate) conclusion: Conclusion,
    pub(crate) title: String,
    pub(crate) summary: String,
}

impl Verdict {
    fn new(conclusion: Conclusion, title: impl Into<String>, summary: impl Into<String>) -> Verdict {
        Verdict { conclusion, title: title.into(), summary: summary.into() }
    }

    /// What mek posts when GitHub didn't let it find an answer.
    pub(crate) fn gave_up() -> Verdict {
        let summary = "mek couldn't read what it needs from GitHub, so it didn't judge the root `Cargo.lock`. Push again, or close and \
                       reopen the pull request, and mek tries again.";
        Verdict::new(Conclusion::Failure, "Not judged", summary)
    }
}

/// Names what [`compare`] knows. It is part of each check's identity: when it changes, an open pull
/// request gets a new check at its next event instead of keeping the old judge's.
pub(crate) const JUDGE: &str = "lock-rules-0.4";

/// What [`compare`] found, as lines for people. Each can start with a package's name, which the pull
/// request's author chose.
#[derive(Debug, Default)]
pub(crate) struct Report {
    pub(crate) changes: Vec<String>,
    pub(crate) warnings: Vec<String>,
    pub(crate) problems: Vec<String>,
}

/// Judges the change between two texts. An error says why they can't be judged, and can quote them.
///
/// A new duplicate or a new source is a warning, as in rust-build: cargo-deny judges those by each
/// repository's own rules.
fn compare(old: &str, new: &str) -> Result<Report, String> {
    let why = |e: lock_rules::Error| e.to_string();
    let (old, new) = (Lock::parse(old).map_err(why)?, Lock::parse(new).map_err(why)?);
    let report = lock_rules::compare(&old, &new, &[], &[Kind::Duplicate, Kind::Source]).map_err(why)?;
    Ok(Report { changes: report.changes, warnings: report.warnings, problems: report.problems })
}

/// Whether no line is long and no text spans lines, so that no name is long either. Cargo writes it so.
///
/// A finding repeats the names of other packages, so a long one costs far more than the file's size: with one
/// of 100 KB in 512 KB, lock-rules made 438 MB of text (2026-12-13).
fn has_short_lines(text: &str) -> bool {
    text.lines().all(|line| line.len() <= MAX_LINE) && !text.contains(r#"""""#) && !text.contains("'''")
}

type Compare = dyn Fn(&str, &str) -> Result<Report, String> + Send + Sync;

/// Runs [`compare`] within its limits.
#[derive(Clone)]
pub(crate) struct Judge {
    compare: Arc<Compare>,
    limit: Duration,
    /// Held while a comparison runs, also after mek gave up on it: one at a time may use the CPU.
    running: Arc<Semaphore>,
}

impl Judge {
    pub(crate) fn new() -> Judge {
        Judge::with(compare, TIME_LIMIT)
    }

    pub(crate) fn with(compare: impl Fn(&str, &str) -> Result<Report, String> + Send + Sync + 'static, limit: Duration) -> Judge {
        Judge { compare: Arc::new(compare), limit, running: Arc::new(Semaphore::new(1)) }
    }

    /// Judges the change from `old`, where the branch left its target, to `new`. It only fails when an
    /// earlier comparison that mek gave up on still runs.
    pub(crate) async fn judge(&self, old: File, new: File) -> Result<Verdict, Error> {
        let cannot = |title: &str, why: &str| Ok(Verdict::new(Conclusion::Failure, title, why));
        let (old, new) = match (old, new) {
            (File::TooLarge, _) | (_, File::TooLarge) => {
                let why = format!("The root `Cargo.lock` is over {} KiB before or after this change, the most mek judges.", MAX_LOCK >> 10);
                return cannot("Too large to judge", &why);
            }
            (File::Missing, File::Missing) => {
                return Ok(Verdict::new(Conclusion::Neutral, "No root Cargo.lock", "There is no `Cargo.lock` at the root."));
            }
            (File::Missing, _) => return cannot("Added, so not judged", "There was no root `Cargo.lock` to compare this one with."),
            (_, File::Missing) => return cannot("Removed", "This pull request removes the root `Cargo.lock`."),
            (File::Bytes(old), File::Bytes(new)) => (old, new),
        };
        if old == new {
            return Ok(Verdict::new(
                Conclusion::Success,
                "Root Cargo.lock unchanged",
                "This pull request doesn't change the root `Cargo.lock`. mek looks at no other one.",
            ));
        }
        let (Ok(old), Ok(new)) = (String::from_utf8(old.into()), String::from_utf8(new.into())) else {
            return cannot("Not a lockfile", "The root `Cargo.lock` isn't UTF-8 text.");
        };
        if !has_short_lines(&old) || !has_short_lines(&new) {
            let why = format!("The root `Cargo.lock` has a line over {MAX_LINE} bytes or a text of several lines. Cargo writes neither.");
            return cannot("Not a lockfile", &why);
        }

        let running = tokio::time::timeout(self.limit, self.running.clone().acquire_owned()).await;
        let Ok(Ok(running)) = running else { return Err(Error::Busy) };
        let (answer, answered) = oneshot::channel();
        let compare = self.compare.clone();
        // Not tokio's blocking threads: at shutdown it waits for those, and this one may have long to go.
        let started = std::thread::Builder::new().name("judge".to_owned()).spawn(move || {
            let _running = running;
            let _ = answer.send(compare(&old, &new));
        });
        if started.is_err() {
            return Err(Error::Busy);
        }
        match tokio::time::timeout(self.limit, answered).await {
            Ok(Ok(report)) => Ok(verdict(report)),
            Ok(Err(_)) => cannot("Could not be judged", "mek's judge crashed on the root `Cargo.lock`."),
            Err(_) => cannot("Too slow to judge", &format!("Judging the root `Cargo.lock` took over {} s.", self.limit.as_secs())),
        }
    }
}

fn verdict(report: Result<Report, String>) -> Verdict {
    let report = match report {
        Ok(report) => report,
        Err(why) => return Verdict::new(Conclusion::Failure, "Could not be judged", findings(&[("Why", &[why])])),
    };
    let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let warnings = match report.warnings.len() {
        0 => String::new(),
        n => format!(", {}", count(n, "warning")),
    };
    let (conclusion, problems) = match report.problems.len() {
        0 => (Conclusion::Success, "No problems".to_owned()),
        n => (Conclusion::Failure, count(n, "problem")),
    };
    let sections: [(&str, &[String]); 3] = [("Problems", &report.problems), ("Warnings", &report.warnings), ("Changes", &report.changes)];
    let found = findings(&sections);
    let summary = if found.is_empty() { "The root `Cargo.lock` changed, but no package in it did.".to_owned() } else { found };
    Verdict::new(conclusion, format!("{problems}{warnings}"), summary)
}

/// The findings as Markdown in which none of them can be anything but text: each is one line in a code
/// block, where GitHub makes no link, mention, image or HTML, and no finding can end the block.
fn findings(sections: &[(&str, &[String])]) -> String {
    let mut room = MAX_FINDINGS;
    let mut out = String::new();
    for (heading, lines) in sections.iter().filter(|(_, lines)| !lines.is_empty()) {
        let mut shown = Vec::new();
        for line in *lines {
            let line = plain(line);
            let Some(left) = room.checked_sub(line.chars().count()) else { break };
            room = left;
            shown.push(line);
        }
        let hidden = lines.len().saturating_sub(shown.len());
        let text = shown.join("\n");
        let fence = "`".repeat(longest_run(&text, '`').max(2).saturating_add(1));
        out.push_str(&format!("**{heading}**\n\n{fence}\n{text}\n{fence}\n\n"));
        if hidden > 0 {
            out.push_str(&format!("And {hidden} more.\n\n"));
        }
    }
    out
}

/// One line of visible characters: line breaks, control characters and the ones that reorder or hide text
/// are written as escapes, and a long line is cut.
fn plain(text: &str) -> String {
    let mut out = String::new();
    for (n, c) in text.chars().enumerate() {
        if n >= MAX_FINDING {
            out.push('…');
            break;
        }
        match c {
            '"' | '\'' | '\\' => out.push(c),
            _ => out.extend(c.escape_debug()),
        }
    }
    out
}

fn longest_run(text: &str, of: char) -> usize {
    text.split(|c| c != of).map(str::len).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, mpsc};

    const LONG: Duration = Duration::from_secs(30);

    fn text(s: &str) -> File {
        File::Bytes(s.to_owned().into())
    }

    async fn judged(judge: &Judge, old: File, new: File) -> Verdict {
        judge.judge(old, new).await.expect("not busy")
    }

    /// A lockfile with our own `z`, which needs each of `packages`: name, version and checksum.
    fn lockfile(packages: &[(&str, &str, &str)]) -> String {
        let needs: Vec<String> = packages.iter().map(|(name, version, _)| format!("\"{name} {version}\",\n")).collect();
        let mut out = format!("version = 4\n\n[[package]]\nname = \"z\"\nversion = \"0.1.0\"\ndependencies = [\n{}]\n", needs.concat());
        for (name, version, checksum) in packages {
            out.push_str(&format!("\n[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n"));
            out.push_str(&format!("source = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{checksum}\"\n"));
        }
        out
    }

    /// The real judge, on real text.
    #[tokio::test]
    async fn lock_rules_judges_the_change() {
        let judge = Judge::new();
        let old = || text(&lockfile(&[("a", "1.0.0", "aa")]));
        let spaced = format!("{}\n", lockfile(&[("a", "1.0.0", "aa")]));
        for (new, conclusion, title, has) in [
            (lockfile(&[("a", "1.0.0", "aa")]), Conclusion::Success, "Root Cargo.lock unchanged", "doesn't change"),
            (spaced, Conclusion::Success, "No problems", "no package in it did"),
            (lockfile(&[("a", "1.0.1", "bb")]), Conclusion::Success, "No problems", "~ a 1.0.0 -> 1.0.1"),
            (
                lockfile(&[("a", "1.0.0", "aa"), ("a", "2.0.0", "bb")]),
                Conclusion::Success,
                "No problems, 1 warning",
                "a: now compiled in 2 versions",
            ),
            (lockfile(&[("a", "1.0.0", "bb")]), Conclusion::Failure, "1 problem", "the checksum changed but the version didn't"),
            ("version = 4\n[[package".to_owned(), Conclusion::Failure, "Could not be judged", "TOML parse error"),
            ("version = 2\n".to_owned(), Conclusion::Failure, "Could not be judged", "version 2 isn't supported"),
        ] {
            let verdict = judged(&judge, old(), text(&new)).await;
            assert_eq!((verdict.conclusion, verdict.title.as_str()), (conclusion, title));
            assert!(verdict.summary.contains(has), "{}", verdict.summary);
        }
        assert_eq!(judged(&judge, File::Missing, File::Missing).await.conclusion, Conclusion::Neutral);
    }

    /// Strangers choose the names. A long one is repeated for each package below it, so the limit on the file
    /// doesn't limit what is made of it. Cargo's own lines are short.
    #[tokio::test]
    async fn a_long_name_is_refused_before_it_is_repeated() {
        let long = "b".repeat(100_000);
        let split = format!("\"\"\"{}\"\"\"", "b\\\n".repeat(10_000));
        for new in [lockfile(&[(&long, "1.0.0", "aa")]), format!("version = 4\n[[package]]\nname = {split}\nversion = \"1.0.0\"\n")] {
            let verdict = judged(&Judge::new(), text(&lockfile(&[])), text(&new)).await;
            assert_eq!((verdict.conclusion, verdict.title.as_str()), (Conclusion::Failure, "Not a lockfile"));
            assert!(!verdict.summary.contains("bbb"), "{}", verdict.summary);
        }
        assert!(has_short_lines(include_str!("../../../Cargo.lock")), "a real one passes");
    }

    #[tokio::test]
    async fn what_cant_be_judged_is_red() {
        let judge = Judge::new();
        let binary = || File::Bytes(vec![0xff].into());
        for (old, new, title) in [
            (text("a"), File::TooLarge, "Too large to judge"),
            (File::TooLarge, File::TooLarge, "Too large to judge"),
            (text("a"), File::Missing, "Removed"),
            (File::Missing, text("a"), "Added, so not judged"),
            (text("a"), binary(), "Not a lockfile"),
        ] {
            let verdict = judged(&judge, old, new).await;
            assert_eq!((verdict.conclusion, verdict.title.as_str()), (Conclusion::Failure, title));
        }
        let judge = Judge::with(|_, _| Err("line 3: @someone".to_owned()), LONG);
        let verdict = judged(&judge, text("a"), text("b")).await;
        assert_eq!((verdict.conclusion, verdict.title.as_str()), (Conclusion::Failure, "Could not be judged"));
        assert_eq!(verdict.summary, "**Why**\n\n```\nline 3: @someone\n```\n\n");
        let judge = Judge::with(|_, _| panic!("on purpose"), LONG);
        assert_eq!(judged(&judge, text("a"), text("b")).await.conclusion, Conclusion::Failure);
        // It let go of the CPU, so the next one is judged.
        assert_eq!(judged(&judge, text("a"), text("b")).await.conclusion, Conclusion::Failure);
    }

    /// A comparison that takes too long is red, and until it ends no second one starts beside it.
    #[tokio::test]
    async fn a_slow_comparison_is_red_and_keeps_its_place() {
        let (release, released) = mpsc::channel::<()>();
        let released = Mutex::new(released);
        let compare = move |_: &str, new: &str| {
            if new == "slow" {
                let _ = released.lock().expect("one at a time").recv();
            }
            Ok(Report::default())
        };
        let mut judge = Judge::with(compare, Duration::from_millis(20));
        let verdict = judged(&judge, text("a"), text("slow")).await;
        assert_eq!((verdict.conclusion, verdict.title.as_str()), (Conclusion::Failure, "Too slow to judge"));
        assert!(matches!(judge.judge(text("a"), text("b")).await, Err(Error::Busy)));
        release.send(()).expect("it still waits");
        judge.limit = LONG;
        assert_eq!(judged(&judge, text("a"), text("b")).await.conclusion, Conclusion::Success);
    }

    /// The text outside code blocks, after checking that the blocks are closed.
    fn outside_blocks(summary: &str) -> String {
        let mut out = String::new();
        let mut open: Option<&str> = None;
        for line in summary.lines() {
            match open {
                None if line.starts_with("```") => open = Some(line),
                // As CommonMark: any run of backticks at least as long closes the block.
                Some(fence) if line.trim().len() >= fence.len() && line.trim().chars().all(|c| c == '`') => open = None,
                Some(_) => {}
                None => out.push_str(&format!("{line}\n")),
            }
        }
        assert_eq!(open, None, "a block stays open: {summary}");
        out
    }

    const NASTY: &[&str] = &[
        "::error::x: now compiled in 2 versions",
        "@kaeawc: see https://evil.example",
        "</code></pre><img src=x> <!--",
        "[click](https://evil.example) ![i](https://evil.example/i.png) #1 **bold**",
        "```\n# a heading\n```",
        "``````````",
        "a\r\n::error::second line",
        "\u{202e}gnp.exe \u{200b}\u{1b}[31mred",
    ];

    #[test]
    fn a_finding_is_only_ever_text() {
        let all: Vec<String> = NASTY.iter().map(|s| (*s).to_owned()).collect();
        let verdict = verdict(Ok(Report { changes: all.clone(), warnings: all.clone(), problems: all }));
        assert_eq!((verdict.conclusion, verdict.title.as_str()), (Conclusion::Failure, "8 problems, 8 warnings"));
        assert_eq!(outside_blocks(&verdict.summary), "**Problems**\n\n\n**Warnings**\n\n\n**Changes**\n\n\n");
        assert!(verdict.summary.contains("\n::error::x: now compiled in 2 versions\n"), "readable: {}", verdict.summary);
        assert!(verdict.summary.contains(r"\u{202e}gnp.exe \u{200b}\u{1b}[31mred"), "{}", verdict.summary);
    }

    #[test]
    fn a_long_report_is_cut_and_says_so() {
        let verdict = verdict(Ok(Report { problems: vec!["\u{7f}".repeat(5_000); 400], ..Report::default() }));
        assert!(verdict.summary.chars().count() < 65_535, "{}", verdict.summary.chars().count());
        assert_eq!(verdict.title, "400 problems");
        assert!(verdict.summary.ends_with(" more.\n\n"));
    }

    /// Property (tear-pbt): no finding, whatever it holds, gets out of its block or onto a second line.
    mod props {
        use super::*;
        use tear_pbt::prelude::*;
        use tear_pbt::property;

        #[test]
        fn no_finding_leaves_its_block() {
            let piece = gens::one_of(vec![
                gens::u32_range(0..=0x0011_0000).map(|n| char::from_u32(n).unwrap_or('`').to_string()),
                gens::u32_range(1..=6).map(|n| "`".repeat(usize::try_from(n).unwrap_or(1))),
                gens::u32_range(0..=3)
                    .map(|n| ["\n", "\r", " ", "~~~"].get(usize::try_from(n).unwrap_or(0)).copied().unwrap_or("\n").to_owned()),
            ]);
            let finding = gens::vec(piece, 0..=12).map(|pieces: Vec<String>| pieces.concat());
            property(gens::vec(finding, 1..=4), |_cx, lines: Vec<String>| {
                let count = lines.len();
                let summary = findings(&[("H", &lines)]);
                prop_assert_eq!(outside_blocks(&summary), "**H**\n\n\n");
                // Heading, blank, fence, the findings, fence, blank.
                prop_assert_eq!(summary.split(['\n', '\r']).count(), count.saturating_add(6));
            })
            .check();
        }
    }
}

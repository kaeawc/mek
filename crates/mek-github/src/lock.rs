//! What mek says about a change to `Cargo.lock`.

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

/// What the check says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub conclusion: Conclusion,
    pub title: String,
    pub summary: String,
}

impl Verdict {
    pub(crate) fn new(conclusion: Conclusion, title: &str, summary: &str) -> Verdict {
        Verdict { conclusion, title: title.to_owned(), summary: summary.to_owned() }
    }
}

/// Names what [`judge`] knows. It is part of each check's identity: when it changes, an open pull
/// request gets a new check at its next event instead of keeping the old judge's.
pub(crate) const JUDGE: &str = "stand-in-1";

/// Judges the change from `old` to `new`, each the text of a `Cargo.lock` or `None` where there is none.
/// The text can come from a fork: anyone can have written it.
///
/// **A stand-in** until lock-rules has a library. It only sees whether the file changed, so a change is
/// never green. lock-rules goes here, and [`JUDGE`] then names its version.
pub fn judge(old: Option<&[u8]>, new: Option<&[u8]>) -> Verdict {
    match (old, new) {
        (None, None) => Verdict::new(Conclusion::Neutral, "No Cargo.lock", "This repository has no `Cargo.lock` at its root."),
        _ if old == new => Verdict::new(Conclusion::Success, "Unchanged", "This pull request doesn't change `Cargo.lock`."),
        _ => Verdict::new(
            Conclusion::Neutral,
            "Changed, not judged",
            "This pull request changes `Cargo.lock`. mek can't judge the change yet, so this says nothing about it.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stand_in_is_green_only_for_no_change() {
        let conclusion = |old: Option<&str>, new: Option<&str>| judge(old.map(str::as_bytes), new.map(str::as_bytes)).conclusion;
        assert_eq!(conclusion(Some("a"), Some("a")), Conclusion::Success);
        for (old, new) in [(Some("a"), Some("b")), (None, Some("a")), (Some("a"), None), (None, None)] {
            assert_eq!(conclusion(old, new), Conclusion::Neutral, "{old:?} -> {new:?}");
        }
    }
}

//! What a person calls a proposed change: a change request, mek's own word, or a pull request, as
//! GitHub says (owner, 2026-12-19). Each person picks one when they sign up and can change it in
//! their settings; the app then says that word wherever it names one, in titles, tabs, actions and
//! the palette. Commands keep their names (`mek pr ...`), so scripts work for everyone.

/// The word a person reads for a proposed change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Term {
    /// mek's own word, and the one shown until a person picks.
    #[default]
    ChangeRequest,
    PullRequest,
}

/// One label of the app that names a change, and what it says for each [`Term`]. The labels of
/// [`crate::TABS`], [`crate::SURFACES`] and [`crate::ACTIONS`] that name one are all here (tested).
struct Label {
    plain: &'static str,
    change: &'static str,
    pull: &'static str,
}

const fn label(plain: &'static str, change: &'static str, pull: &'static str) -> Label {
    Label { plain, change, pull }
}

/// Every label that names a change, sorted by the label the tables use.
const LABELS: &[Label] = &[
    label("Change", "Change request", "Pull request"),
    label("Changes", "Change requests", "Pull requests"),
    label("New change", "New change request", "New pull request"),
    label("Open changes", "Open change requests", "Open pull requests"),
];

/// Labels with the word "change" in them that name no proposed change.
pub const NOT_A_CHANGE: &[&str] = &["Change setting"];

impl Term {
    /// Both, in the order the question at sign-up offers them.
    pub const ALL: [Term; 2] = [Term::ChangeRequest, Term::PullRequest];

    /// How the account API and the database name it.
    pub const fn id(self) -> &'static str {
        match self {
            Term::ChangeRequest => "change-request",
            Term::PullRequest => "pull-request",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.id() == id)
    }

    /// The word, as in a sentence: "change request".
    pub const fn one(self) -> &'static str {
        match self {
            Term::ChangeRequest => "change request",
            Term::PullRequest => "pull request",
        }
    }

    /// More than one, as in a sentence: "change requests".
    pub const fn many(self) -> &'static str {
        match self {
            Term::ChangeRequest => "change requests",
            Term::PullRequest => "pull requests",
        }
    }

    /// As a title: "Change requests".
    pub const fn title(self) -> &'static str {
        match self {
            Term::ChangeRequest => "Change requests",
            Term::PullRequest => "Pull requests",
        }
    }

    /// Its initials: "CR" or "PR".
    pub const fn short(self) -> &'static str {
        match self {
            Term::ChangeRequest => "CR",
            Term::PullRequest => "PR",
        }
    }

    /// The other one, which the setting switches to.
    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Term::ChangeRequest => Term::PullRequest,
            Term::PullRequest => Term::ChangeRequest,
        }
    }

    /// `text`, a label of the app's tables, in this word: "Changes" reads "Pull requests". A label
    /// that names no change comes back as it is.
    pub fn say(self, text: &'static str) -> &'static str {
        LABELS.iter().find(|l| l.plain == text).map_or(text, |l| match self {
            Term::ChangeRequest => l.change,
            Term::PullRequest => l.pull,
        })
    }
}

/// Whether `text` has the word "change" or "changes" in it, in any case.
pub fn names_change(text: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphabetic()).any(|w| w.eq_ignore_ascii_case("change") || w.eq_ignore_ascii_case("changes"))
}

/// Whether [`Term::say`] knows `text`.
pub fn known(text: &str) -> bool {
    LABELS.iter().any(|l| l.plain == text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ACTIONS, SURFACES, TABS};

    #[test]
    fn ids_read_back() {
        for t in Term::ALL {
            assert_eq!(Term::parse(t.id()), Some(t));
            assert_eq!(t.other().other(), t);
        }
        assert_eq!(Term::parse("change"), None);
        assert_eq!(Term::parse(""), None);
        assert_eq!(Term::default(), Term::ChangeRequest, "mek's own word until a person picks");
    }

    /// Every label of the tables that names a change reads in either word: none is left saying
    /// "change" to a person who picked pull requests.
    #[test]
    fn every_label_that_names_a_change_has_both_words() {
        let labels = TABS.iter().map(|t| t.title).chain(SURFACES.iter().map(|s| s.title)).chain(ACTIONS.iter().map(|a| a.label));
        for text in labels.filter(|l| names_change(l)) {
            assert!(known(text) || NOT_A_CHANGE.contains(&text), "`{text}` names a change: add it to LABELS or NOT_A_CHANGE");
            if known(text) {
                assert!(!names_change(Term::PullRequest.say(text)), "`{text}` still says change");
                assert!(Term::ChangeRequest.say(text).contains("hange request"), "`{text}`");
            }
        }
    }

    #[test]
    fn labels_read_in_the_word_picked() {
        assert_eq!(Term::PullRequest.say("Changes"), "Pull requests");
        assert_eq!(Term::ChangeRequest.say("Changes"), "Change requests");
        assert_eq!(Term::PullRequest.say("New change"), "New pull request");
        assert_eq!(Term::PullRequest.say("Change setting"), "Change setting");
        assert_eq!(Term::PullRequest.say("Inbox"), "Inbox");
        let sorted: Vec<_> = LABELS.iter().map(|l| l.plain).collect();
        let mut want = sorted.clone();
        want.sort_unstable();
        assert_eq!(sorted, want, "LABELS sorted");
    }

    #[test]
    fn names_change_reads_whole_words() {
        assert!(names_change("Open changes"));
        assert!(names_change("Change"));
        assert!(!names_change("Changelog"));
        assert!(!names_change("Exchange"));
    }
}

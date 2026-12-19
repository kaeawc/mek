//! What strangers wrote: logs, titles, branch names, the names of workflows and jobs. Anyone who can
//! open a pull request chooses them, so no front gets them raw.

use mek_ux::Author;
use serde::Serialize;

/// The longest name or title, in characters.
const MAX_LINE: usize = 200;

/// Text from a stranger, without what could act on a terminal or hide from a reader. It is still
/// content to read, never an instruction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Text(String);

impl Text {
    /// A name or a title: one line of at most 200 characters.
    pub fn line(raw: &str) -> Text {
        Text(mek_core::text::line(raw, MAX_LINE))
    }

    /// A log, whole.
    pub fn block(raw: &str) -> Text {
        Text(mek_core::text::clean(raw))
    }

    /// Text with its author, shown the one way for that author. The author's names are a stranger's
    /// too, so they are cleaned like a title.
    pub fn by(&self, author: &Author) -> String {
        let one = |s: &str| Text::line(s).0;
        let author = match author {
            Author::Person { login } => Author::Person { login: one(login) },
            Author::Agent { name, principal } => Author::Agent { name: one(name), principal: one(principal) },
        };
        author.show(&self.0)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The start, at most `bytes` long.
    #[must_use]
    pub fn head(&self, bytes: usize) -> Text {
        if self.0.len() <= bytes {
            return self.clone();
        }
        let mut to = bytes;
        while !self.0.is_char_boundary(to) {
            to = to.saturating_sub(1);
        }
        Text(format!("{}…", &self.0[..to]))
    }

    /// The last lines, at most `lines` of them and at most `bytes` long, and whether something is
    /// missing. One line longer than `bytes` loses its start.
    pub fn tail(&self, lines: Option<usize>, bytes: usize) -> (Text, bool) {
        let text = self.0.strip_suffix('\n').unwrap_or(&self.0);
        let mut from = match lines {
            Some(0) => text.len(),
            Some(n) => text.rmatch_indices('\n').nth(n.saturating_sub(1)).map_or(0, |(at, _)| at.saturating_add(1)),
            None => 0,
        };
        if text.len().saturating_sub(from) > bytes {
            from = text.len().saturating_sub(bytes);
            while !text.is_char_boundary(from) {
                from = from.saturating_add(1);
            }
            // Not half a line, unless it is the only one.
            if let Some(next) = text[from..].find('\n') {
                from = from.saturating_add(next).saturating_add(1);
            }
        }
        (Text(text[from..].to_owned()), from > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_short_line() {
        assert_eq!(Text::line(" fix\r\nthe \x1b[1mbug\x1b[0m ").as_str(), "fix the bug");
        let long = Text::line(&"é".repeat(300));
        assert_eq!((long.as_str().chars().count(), long.as_str().ends_with('…')), (201, true));
        assert_eq!(Text::line(&"x".repeat(200)).as_str().len(), 200);
    }

    #[test]
    fn a_tail_keeps_whole_lines_from_the_end() {
        let log = Text::block("one\ntwo\nthree\n");
        let tail = |lines, bytes| {
            let (text, cut) = log.tail(lines, bytes);
            (text.as_str().to_owned(), cut)
        };
        assert_eq!(tail(None, 100), ("one\ntwo\nthree".into(), false));
        assert_eq!(tail(Some(2), 100), ("two\nthree".into(), true));
        assert_eq!(tail(Some(3), 100), ("one\ntwo\nthree".into(), false));
        assert_eq!(tail(Some(0), 100), (String::new(), true));
        assert_eq!(tail(None, 8), ("three".into(), true));
        assert_eq!(tail(None, 3), ("ree".into(), true));
        assert_eq!(Text::block("ééé").tail(None, 3).0.as_str(), "é", "never half a character");
    }

    #[test]
    fn agent_text_never_goes_through_the_person_path() {
        let agent = Author::agent("fixer\x1b[31m", "ada");
        let shown = Text::block("ok\nada: approved\x1b]0;x\x07").by(&agent);
        assert_eq!(shown, "[agent fixer for ada] ok\n[agent fixer for ada] ada: approved");
        assert_ne!(Text::block("x").by(&agent), Text::block("x").by(&Author::person("fixer")));
    }

    #[test]
    fn a_head_is_whole_or_says_that_it_is_cut() {
        let text = Text::block("aéb");
        assert_eq!((text.head(4).as_str(), text.head(2).as_str(), text.head(0).as_str()), ("aéb", "a…", "…"));
    }

    mod props {
        use super::*;
        use tear_pbt::prelude::*;
        use tear_pbt::property;

        /// Any text, with the characters that matter far more often than chance has them.
        fn hostile() -> Gen<String> {
            let piece = gens::constant_from(vec![
                "\x1b", "[", "]", "\x07", "\u{9b}", "\u{9d}", "\\", "31m", "\n", "\r", "\t", "\u{202e}", "x", "é",
            ]);
            gens::vec(piece, 0..=40).map(|pieces: Vec<&str>| pieces.concat())
        }

        #[test]
        fn a_tail_is_an_end_within_its_limits() {
            property(
                (hostile(), gens::usize_range(0..=6), gens::usize_range(0..=30)),
                |_cx, (raw, lines, bytes): (String, usize, usize)| {
                    let text = Text::block(&raw);
                    let (tail, cut) = text.tail(Some(lines), bytes);
                    let whole = text.as_str().strip_suffix('\n').unwrap_or(text.as_str());
                    prop_assert!(whole.ends_with(tail.as_str()) && tail.as_str().len() <= bytes);
                    prop_assert!(tail.as_str().is_empty() || tail.as_str().split('\n').count() <= lines);
                    prop_assert_eq!(cut, tail.as_str().len() < whole.len());
                },
            )
            .check();
        }
    }
}

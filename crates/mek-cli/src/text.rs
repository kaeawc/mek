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
        let clean = clean(raw).replace(['\n', '\t'], " ");
        let mut chars = clean.trim().chars();
        let mut line: String = chars.by_ref().take(MAX_LINE).collect();
        if chars.next().is_some() {
            line.push('…');
        }
        Text(line)
    }

    /// A log, whole.
    pub fn block(raw: &str) -> Text {
        Text(clean(raw))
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

/// Removes terminal escape sequences, control characters but the newline and the tab, and characters
/// that are invisible or reorder the line. A carriage return starts a new line, as in a progress bar,
/// so that it can't overwrite one.
///
/// A sequence that isn't closed ends with its line: no text can swallow the lines after it.
fn clean(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' | '\t' => out.push(c),
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    out.push('\n');
                }
            }
            '\x1b' => match chars.peek() {
                Some('[') => {
                    chars.next();
                    skip_csi(&mut chars);
                }
                Some(']' | 'P' | 'X' | '^' | '_') => skip_string(&mut chars),
                _ => {
                    // Intermediates, then one final character.
                    while chars.next_if(|c| matches!(c, ' '..='/')).is_some() {}
                    chars.next_if(|c| matches!(c, '0'..='~'));
                }
            },
            // The same two, as one character.
            '\u{9b}' => skip_csi(&mut chars),
            '\u{90}' | '\u{98}' | '\u{9d}'..='\u{9f}' => skip_string(&mut chars),
            c if c.is_control() || is_hidden(c) => {}
            c => out.push(c),
        }
    }
    out
}

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

/// The rest of `ESC [ … letter`.
fn skip_csi(chars: &mut Chars<'_>) {
    while chars.next_if(|c| matches!(c, ' '..='?')).is_some() {}
    chars.next_if(|c| matches!(c, '@'..='~'));
}

/// The rest of a string sequence, such as a title or a link, up to its end: BEL or `ESC \`.
fn skip_string(chars: &mut Chars<'_>) {
    while let Some(c) = chars.next_if(|c| !matches!(c, '\n' | '\r')) {
        if matches!(c, '\x07' | '\u{9c}') || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
            return;
        }
    }
}

/// Characters a reader can't see, or that make text read in another order than it is written: those that
/// Unicode calls "default ignorable", and the separators and marks beside them.
fn is_hidden(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
        | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0000}'..='\u{e0fff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_sequences_go_and_the_text_stays() {
        for (raw, text) in [
            ("\x1b[31;1merror\x1b[0m: no", "error: no"),
            ("\x1b]0;a title\x07after", "after"),
            ("\x1b]8;;https://evil.example\x1b\\link\x1b]8;;\x1b\\", "link"),
            ("\u{9b}2Jafter", "after"),
            ("\x1bPq#0\x1b\\after", "after"),
            ("\x1b(Bplain\x1b7\x1b=", "plain"),
            ("10%\r20%\r\ndone\n", "10%\n20%\ndone\n"),
            ("a\x08\x00\x07\x7fb\tc", "ab\tc"),
            ("user\u{202e}txt.exe", "usertxt.exe"),
            ("see\u{e0049}\u{e0067} this\u{200b}", "see this"),
            ("a\u{3164}b\u{115f}c\u{34f}d\u{ffa0}\u{1160}", "abcd"),
            ("", ""),
            ("\x1b", ""),
            ("\x1b[31", ""),
        ] {
            assert_eq!(Text::block(raw).as_str(), text, "{raw:?}");
        }
    }

    #[test]
    fn an_open_sequence_hides_only_the_rest_of_its_line() {
        assert_eq!(Text::block("ok\n\x1b]0;hidden\nthe real error\n").as_str(), "ok\n\nthe real error\n");
        assert_eq!(Text::block("\x1b[31\nthe real error").as_str(), "\nthe real error");
    }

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
        fn nothing_that_acts_on_a_terminal_survives_and_no_line_disappears() {
            property(hostile(), |_cx, raw: String| {
                let clean = Text::block(&raw);
                prop_assert!(clean.as_str().chars().all(|c| matches!(c, '\n' | '\t') || !(c.is_control() || is_hidden(c))));
                prop_assert_eq!(&Text::block(clean.as_str()), &clean);
                prop_assert!(clean.as_str().matches('\n').count() >= raw.matches('\n').count());
            })
            .check();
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

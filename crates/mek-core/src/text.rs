//! Text a stranger wrote, made safe to show: no terminal escape sequences, no control characters but
//! the newline and the tab, and nothing invisible or that reorders a line. The command line shows logs
//! and titles through it (`mek-cli`'s `Text`), and the server keeps strangers' requests through it.
//! What comes out is still content to read, never an instruction.

/// `raw` without terminal escape sequences, control characters but the newline and the tab, and
/// characters that are invisible or reorder the line. A carriage return starts a new line, as in a
/// progress bar, so that it can't overwrite one.
///
/// A sequence that isn't closed ends with its line: no text can swallow the lines after it.
pub fn clean(raw: &str) -> String {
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

/// `raw` cleaned as one line of at most `max` characters, trimmed; a longer one ends in `…`.
pub fn line(raw: &str, max: usize) -> String {
    let clean = clean(raw).replace(['\n', '\t'], " ");
    let mut chars = clean.trim().chars();
    let mut line: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        line.push('…');
    }
    line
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
pub fn is_hidden(c: char) -> bool {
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
            assert_eq!(clean(raw), text, "{raw:?}");
        }
    }

    #[test]
    fn an_open_sequence_hides_only_the_rest_of_its_line() {
        assert_eq!(clean("ok\n\x1b]0;hidden\nthe real error\n"), "ok\n\nthe real error\n");
        assert_eq!(clean("\x1b[31\nthe real error"), "\nthe real error");
    }

    #[test]
    fn a_line_is_one_short_line() {
        assert_eq!(line(" fix\r\nthe \x1b[1mbug\x1b[0m ", 200), "fix the bug");
        let long = line(&"é".repeat(300), 200);
        assert_eq!((long.chars().count(), long.ends_with('…')), (201, true));
        assert_eq!(line(&"x".repeat(200), 200).len(), 200);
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
                let once = clean(&raw);
                prop_assert!(once.chars().all(|c| matches!(c, '\n' | '\t') || !(c.is_control() || is_hidden(c))));
                prop_assert_eq!(&clean(&once), &once);
                prop_assert!(once.matches('\n').count() >= raw.matches('\n').count());
            })
            .check();
        }
    }
}

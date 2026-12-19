//! A session of the app: what one window shows, so a person picks up where they left off on the
//! web, the desktop or the command line (owner, 2026-12-18). mek's server keeps it for the person
//! as text it can check and the command line can read, in this crate's one format, with no other
//! dependency so the app carries no parser of its own.
//!
//! The text is lines. A version line, the window's own lines, then the tree of panes in prefix
//! order: a `split` line is followed by its two sides, a `pane` line is one pane. The `nav` line
//! (what the tab list pins, `crate::nav`) is there only when the person changed it from the
//! default, so a session without one reads as before.
//!
//! ```text
//! mek-session 1
//! tabs top
//! theme dark
//! nav pins changes,milestones,issues
//! focus 1
//! max -
//! split right 500
//! pane /northwind/ledger/changes/412/review lens=0 scope=3 sel=0 detail=0
//! pane /northwind/ledger/checks lens=0 scope=3 sel=2 detail=1
//! ```
//!
//! Decoding is strict, as any text from outside: an unknown line, a pane over [`MAX_PANES`], a path
//! that isn't a plain app path, or text over [`MAX_BYTES`] is an error, never a guess.
#![deny(clippy::arithmetic_side_effects)]

use crate::nav::Pins;
use std::fmt::{self, Write as _};

/// The first line, and the format's version.
pub const VERSION_LINE: &str = "mek-session 1";

/// The most panes a window holds (the app's limit).
pub const MAX_PANES: usize = 6;

/// The longest session text.
pub const MAX_BYTES: usize = 4096;

/// The longest path of a pane.
pub const MAX_PATH: usize = 256;

/// The longest session id.
pub const MAX_ID: usize = 40;

/// The smallest and largest share of a split, in thousandths.
pub const MIN_SHARE: u16 = 100;
pub const MAX_SHARE: u16 = 900;

/// Where the tab list sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tabs {
    Side,
    Top,
}

/// The theme the person chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    System,
    Light,
    Dark,
}

/// What one pane shows: its path under `/app` and how it shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pane {
    /// The app's route, such as `/northwind/ledger/checks`: `/` then plain segments.
    pub path: String,
    /// Review's lens.
    pub lens: u8,
    /// Review's scope, from the stack (0) down to a file (3).
    pub scope: u8,
    /// The selected row of its surface.
    pub sel: u16,
    /// Whether the selected item's detail is open.
    pub detail: bool,
}

/// A window's panes: one pane, or a split of two sides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Pane(Pane),
    Split {
        /// Side by side (`right`), or one over the other.
        right: bool,
        /// The first side's share, in thousandths.
        share: u16,
        first: Box<Node>,
        second: Box<Node>,
    },
}

/// One window, as it was left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub tabs: Tabs,
    pub theme: Theme,
    /// What the tab list pins. `None`: the default preset.
    pub pins: Option<Pins>,
    /// The focused pane, counted from 0 in the tree's order.
    pub focus: usize,
    /// The pane shown alone, if one is.
    pub maximized: Option<usize>,
    pub root: Node,
}

/// Why a session's text was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    TooLong,
    Version,
    /// A line, counted from 1, that isn't what belongs there.
    Line(usize),
    TooManyPanes,
    /// The focused or maximized pane isn't one of the panes.
    NoSuchPane,
    /// The text ends before the session does.
    Ended,
    /// Lines after the last pane.
    Trailing(usize),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::TooLong => write!(f, "a session is at most {MAX_BYTES} bytes"),
            Error::Version => write!(f, "a session starts with `{VERSION_LINE}`"),
            Error::Line(n) => write!(f, "line {n} of the session isn't what belongs there"),
            Error::TooManyPanes => write!(f, "a session holds at most {MAX_PANES} panes"),
            Error::NoSuchPane => write!(f, "the focused or maximized pane isn't one of the panes"),
            Error::Ended => write!(f, "the session ends before its last pane"),
            Error::Trailing(n) => write!(f, "line {n} of the session comes after its last pane"),
        }
    }
}

impl std::error::Error for Error {}

/// Whether `id` is a session's id: lowercase letters, digits and `-`, as the app makes them.
pub fn plain_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Whether `path` is an app path a session may hold: `/`, then segments of letters, digits, `.`,
/// `-` and `_`, as owners, repositories, numbers and the app's own words are.
pub fn plain_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix('/') else { return false };
    path.len() <= MAX_PATH
        && (rest.is_empty()
            || rest.split('/').all(|seg| {
                !seg.is_empty()
                    && seg != "."
                    && seg != ".."
                    && seg.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            }))
}

impl Node {
    /// The panes, in the tree's order.
    pub fn panes(&self) -> Vec<&Pane> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect<'a>(&'a self, out: &mut Vec<&'a Pane>) {
        match self {
            Node::Pane(p) => out.push(p),
            Node::Split { first, second, .. } => {
                first.collect(out);
                second.collect(out);
            }
        }
    }

    fn write(&self, out: &mut String) {
        match self {
            Node::Pane(p) => {
                let _ = writeln!(out, "pane {} lens={} scope={} sel={} detail={}", p.path, p.lens, p.scope, p.sel, u8::from(p.detail));
            }
            Node::Split { right, share, first, second } => {
                let _ = writeln!(out, "split {} {share}", if *right { "right" } else { "down" });
                first.write(out);
                second.write(out);
            }
        }
    }
}

impl Session {
    /// One pane at `path`, as a window opens.
    pub fn single(path: &str) -> Session {
        Session {
            tabs: Tabs::Side,
            theme: Theme::System,
            pins: None,
            focus: 0,
            maximized: None,
            root: Node::Pane(Pane { path: path.to_owned(), lens: 0, scope: 3, sel: 0, detail: false }),
        }
    }

    /// The panes, in the tree's order.
    pub fn panes(&self) -> Vec<&Pane> {
        self.root.panes()
    }

    /// The focused pane.
    pub fn focused(&self) -> Option<&Pane> {
        self.panes().get(self.focus).copied()
    }

    /// The text mek's server keeps.
    pub fn encode(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "{VERSION_LINE}");
        let _ = writeln!(out, "tabs {}", if self.tabs == Tabs::Top { "top" } else { "side" });
        let theme = match self.theme {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
        };
        let _ = writeln!(out, "theme {theme}");
        match &self.pins {
            Some(Pins::Preset(p)) => {
                let _ = writeln!(out, "nav preset {}", p.id);
            }
            Some(Pins::Own(v)) if v.is_empty() => out.push_str("nav pins -\n"),
            Some(Pins::Own(v)) => {
                let _ = writeln!(out, "nav pins {}", v.join(","));
            }
            None => {}
        }
        let _ = writeln!(out, "focus {}", self.focus);
        match self.maximized {
            Some(n) => {
                let _ = writeln!(out, "max {n}");
            }
            None => out.push_str("max -\n"),
        }
        self.root.write(&mut out);
        out
    }

    /// Reads a session's text, strictly.
    pub fn decode(text: &str) -> Result<Session, Error> {
        if text.len() > MAX_BYTES {
            return Err(Error::TooLong);
        }
        let mut lines = text.lines().enumerate().map(|(i, l)| (i.saturating_add(1), l)).peekable();
        if lines.next().map(|(_, l)| l) != Some(VERSION_LINE) {
            return Err(Error::Version);
        }
        let mut field = |name: &str| -> Result<(usize, String), Error> {
            let (n, line) = lines.next().ok_or(Error::Ended)?;
            let value = line.strip_prefix(name).and_then(|v| v.strip_prefix(' ')).ok_or(Error::Line(n))?;
            Ok((n, value.to_owned()))
        };
        let (n, tabs) = field("tabs")?;
        let tabs = match tabs.as_str() {
            "side" => Tabs::Side,
            "top" => Tabs::Top,
            _ => return Err(Error::Line(n)),
        };
        let (n, theme) = field("theme")?;
        let theme = match theme.as_str() {
            "system" => Theme::System,
            "light" => Theme::Light,
            "dark" => Theme::Dark,
            _ => return Err(Error::Line(n)),
        };
        let pins = match lines.next_if(|(_, l)| l.starts_with("nav ")) {
            Some((n, line)) => Some(pins(line).ok_or(Error::Line(n))?),
            None => None,
        };
        let mut field = |name: &str| -> Result<(usize, String), Error> {
            let (n, line) = lines.next().ok_or(Error::Ended)?;
            let value = line.strip_prefix(name).and_then(|v| v.strip_prefix(' ')).ok_or(Error::Line(n))?;
            Ok((n, value.to_owned()))
        };
        let (n, focus) = field("focus")?;
        let focus = number::<usize>(&focus).ok_or(Error::Line(n))?;
        let (n, max) = field("max")?;
        let maximized = if max == "-" { None } else { Some(number::<usize>(&max).ok_or(Error::Line(n))?) };
        let mut count = 0usize;
        let root = node(&mut lines, &mut count, 0)?;
        if let Some((n, _)) = lines.next() {
            return Err(Error::Trailing(n));
        }
        if focus >= count || maximized.is_some_and(|m| m >= count) {
            return Err(Error::NoSuchPane);
        }
        Ok(Session { tabs, theme, pins, focus, maximized, root })
    }
}

/// A `nav` line's pins: `nav preset <id>` or `nav pins <chunk>,<chunk>` (`-` for none), each a
/// surface that can be pinned, once.
fn pins(line: &str) -> Option<Pins> {
    let mut words = line.split(' ').skip(1);
    let pins = match (words.next(), words.next()) {
        (Some("preset"), Some(id)) => Pins::preset(id),
        (Some("pins"), Some("-")) => Some(Pins::Own(Vec::new())),
        (Some("pins"), Some(list)) => Pins::own(list.split(',')),
        _ => None,
    }?;
    words.next().is_none().then_some(pins)
}

/// A number as this format writes it: digits only, no sign, no leading zero.
fn number<T: std::str::FromStr>(text: &str) -> Option<T> {
    let plain = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) && (text == "0" || !text.starts_with('0'));
    if plain { text.parse().ok() } else { None }
}

fn node<'a>(lines: &mut impl Iterator<Item = (usize, &'a str)>, count: &mut usize, depth: usize) -> Result<Node, Error> {
    let (n, line) = lines.next().ok_or(Error::Ended)?;
    // A tree of MAX_PANES panes is at most MAX_PANES - 1 splits deep.
    if depth >= MAX_PANES {
        return Err(Error::TooManyPanes);
    }
    let mut words = line.split(' ');
    match words.next() {
        Some("split") => {
            let right = match words.next() {
                Some("right") => true,
                Some("down") => false,
                _ => return Err(Error::Line(n)),
            };
            let share = words.next().and_then(number::<u16>).filter(|s| (MIN_SHARE..=MAX_SHARE).contains(s)).ok_or(Error::Line(n))?;
            if words.next().is_some() {
                return Err(Error::Line(n));
            }
            let deeper = depth.saturating_add(1);
            let first = Box::new(node(lines, count, deeper)?);
            let second = Box::new(node(lines, count, deeper)?);
            Ok(Node::Split { right, share, first, second })
        }
        Some("pane") => {
            *count = count.saturating_add(1);
            if *count > MAX_PANES {
                return Err(Error::TooManyPanes);
            }
            let path = words.next().filter(|p| plain_path(p)).ok_or(Error::Line(n))?;
            let mut value = |key: &str| words.next().and_then(|w| w.strip_prefix(key)).and_then(|v| v.strip_prefix('=')).map(str::to_owned);
            let lens = value("lens").as_deref().and_then(number::<u8>).ok_or(Error::Line(n))?;
            let scope = value("scope").as_deref().and_then(number::<u8>).filter(|s| *s <= 3).ok_or(Error::Line(n))?;
            let sel = value("sel").as_deref().and_then(number::<u16>).ok_or(Error::Line(n))?;
            let detail = match value("detail").as_deref() {
                Some("0") => false,
                Some("1") => true,
                _ => return Err(Error::Line(n)),
            };
            if words.next().is_some() {
                return Err(Error::Line(n));
            }
            Ok(Node::Pane(Pane { path: path.to_owned(), lens, scope, sel, detail }))
        }
        _ => Err(Error::Line(n)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(path: &str, sel: u16) -> Node {
        Node::Pane(Pane { path: path.into(), lens: 1, scope: 2, sel, detail: sel % 2 == 1 })
    }

    fn three() -> Session {
        Session {
            tabs: Tabs::Top,
            theme: Theme::Dark,
            pins: Pins::own(["changes", "milestones", "issues"]),
            focus: 2,
            maximized: Some(1),
            root: Node::Split {
                right: true,
                share: 400,
                first: Box::new(pane("/northwind/ledger/changes/412/review", 0)),
                second: Box::new(Node::Split {
                    right: false,
                    share: 650,
                    first: Box::new(pane("/northwind/ledger/checks", 3)),
                    second: Box::new(pane("/", 0)),
                }),
            },
        }
    }

    #[test]
    fn a_session_reads_back_as_written() {
        let s = three();
        let text = s.encode();
        assert!(
            text.starts_with("mek-session 1\ntabs top\ntheme dark\nnav pins changes,milestones,issues\nfocus 2\nmax 1\nsplit right 400\n"),
            "{text}"
        );
        assert_eq!(Session::decode(&text), Ok(s.clone()));
        assert_eq!(s.panes().len(), 3);
        assert_eq!(s.focused().map(|p| p.path.as_str()), Some("/"));
        let one = Session::single("/northwind/ledger");
        assert!(!one.encode().contains("nav"), "the default pins write no line, so an older reader reads it");
        assert_eq!(Session::decode(&one.encode()), Ok(one.clone()));
        for (pins, line) in [(Pins::preset("team"), "nav preset team"), (Pins::own([]), "nav pins -")] {
            let s = Session { pins, ..one.clone() };
            assert!(s.encode().contains(&format!("{line}\n")));
            assert_eq!(Session::decode(&s.encode()), Ok(s));
        }
    }

    #[test]
    fn only_plain_app_paths() {
        for ok in ["/", "/northwind", "/northwind/ledger/changes/412/review", "/northwind/-/billing"] {
            assert!(plain_path(ok), "{ok}");
        }
        for bad in ["", "northwind", "//x", "/a/../b", "/a/./b", "/a b", "/a?b", "/a#b", "/a\u{202e}", "/%2e%2e", "https://x/y"] {
            assert!(!plain_path(bad), "{bad}");
        }
        assert!(!plain_path(&format!("/{}", "a".repeat(MAX_PATH))));
    }

    #[test]
    fn anything_else_is_refused() {
        let good = three().encode();
        let swap = |from: &str, to: &str| Session::decode(&good.replacen(from, to, 1));
        assert_eq!(Session::decode(""), Err(Error::Version));
        assert_eq!(Session::decode("mek-session 2\n"), Err(Error::Version));
        assert_eq!(swap("tabs top", "tabs left"), Err(Error::Line(2)));
        assert_eq!(swap("theme dark", "theme"), Err(Error::Line(3)));
        assert_eq!(swap("nav pins changes", "nav pins review"), Err(Error::Line(4)));
        assert_eq!(swap("nav pins changes,milestones", "nav pins changes,changes"), Err(Error::Line(4)));
        assert_eq!(swap("nav pins", "nav preset nobody"), Err(Error::Line(4)));
        assert_eq!(swap("nav pins changes,milestones,issues", "nav preset solo extra"), Err(Error::Line(4)));
        assert_eq!(swap("focus 2", "focus 02"), Err(Error::Line(5)));
        assert_eq!(swap("focus 2", "focus 3"), Err(Error::NoSuchPane));
        assert_eq!(swap("max 1", "max 9"), Err(Error::NoSuchPane));
        assert_eq!(swap("split right 400", "split right 50"), Err(Error::Line(7)));
        assert_eq!(swap("split right 400", "split left 400"), Err(Error::Line(7)));
        assert_eq!(swap("detail=0", "detail=2"), Err(Error::Line(8)));
        assert_eq!(swap("scope=2", "scope=4"), Err(Error::Line(8)));
        assert_eq!(swap("lens=1 scope", "scope=1 lens"), Err(Error::Line(8)));
        assert_eq!(swap("/northwind/ledger/checks", "/a/../b"), Err(Error::Line(10)));
        assert_eq!(Session::decode(&format!("{good}pane / lens=0 scope=0 sel=0 detail=0\n")), Err(Error::Trailing(12)));
        assert_eq!(Session::decode(&good.replace("max 1\n", "")), Err(Error::Line(6)));
        assert_eq!(Session::decode(&format!("{good}{}", " ".repeat(MAX_BYTES))), Err(Error::TooLong));
        // Seven panes: one over the limit, however the tree is shaped.
        let mut seven = String::from("mek-session 1\ntabs side\ntheme system\nfocus 0\nmax -\n");
        for _ in 0..6 {
            seven.push_str("split down 500\n");
            seven.push_str("pane / lens=0 scope=0 sel=0 detail=0\n");
        }
        seven.push_str("pane / lens=0 scope=0 sel=0 detail=0\n");
        assert_eq!(Session::decode(&seven), Err(Error::TooManyPanes));
    }

    mod props {
        use super::super::*;
        use tear_pbt::prelude::*;
        use tear_pbt::property;

        /// Session-shaped text, with the pieces that matter far more often than chance has them.
        fn hostile() -> Gen<String> {
            let piece = gens::constant_from(vec![
                "mek-session 1\n",
                "tabs top\n",
                "theme dark\n",
                "nav preset solo\n",
                "nav pins changes,inbox\n",
                "nav pins review\n",
                "focus 0\n",
                "focus 1\n",
                "max -\n",
                "max 0\n",
                "split right 500\n",
                "split down 100\n",
                "pane / lens=0 scope=3 sel=0 detail=0\n",
                "pane /a/b lens=9 scope=1 sel=65535 detail=1\n",
                "pane /../x lens=0 scope=0 sel=0 detail=0\n",
                "\n",
                " ",
                "=",
                "\u{202e}",
                "9999999999999999999999",
                "é",
            ]);
            gens::vec(piece, 0..=24).map(|pieces: Vec<&str>| pieces.concat())
        }

        /// Any text decodes to an error or to a session that encodes to the same session again, within
        /// the limits; decoding never panics.
        #[test]
        fn decoding_is_total_and_round_trips() {
            property(hostile(), |_cx, text: String| {
                if let Ok(s) = Session::decode(&text) {
                    prop_assert!(s.panes().len() <= MAX_PANES && s.focus < s.panes().len());
                    prop_assert!(s.panes().iter().all(|p| plain_path(&p.path)));
                    prop_assert_eq!(Session::decode(&s.encode()), Ok(s.clone()));
                }
            })
            .check();
        }
    }
}

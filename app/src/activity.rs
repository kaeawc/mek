//! One model of activity (PRODUCT.md, Notifications): the Program Status Protocol (OSC 7501),
//! revision 0.4. Every activity item is a record: a path `id`, the `app` that reports it, one of five
//! states, a `kind` when blocked, and an optional progress, title and message.
//!
//! The path is the fold: children of a path fold into their parent, so forty red jobs under
//! `ledger/main` are one record with a count, and clearing a path clears its children. "Needs you"
//! is the `blocked` records, and the action comes from their `kind`.
//!
//! Plain data with no Rune in it, so `mek-cli` can share it later.

/// The five states, the only status words any surface uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Status {
    Blocked,
    Error,
    Working,
    Done,
    Idle,
}

impl Status {
    pub const ALL: [Status; 5] = [Status::Blocked, Status::Error, Status::Working, Status::Done, Status::Idle];

    pub fn word(self) -> &'static str {
        match self {
            Status::Idle => "idle",
            Status::Working => "working",
            Status::Blocked => "blocked",
            Status::Done => "done",
            Status::Error => "error",
        }
    }

    /// One glyph per state, the same on every surface.
    pub fn icon(self) -> &'static str {
        match self {
            Status::Idle => "○",
            Status::Working => "◐",
            Status::Blocked => "◆",
            Status::Done => "●",
            Status::Error => "✕",
        }
    }

    pub fn parse(s: &str) -> Option<Status> {
        Status::ALL.into_iter().find(|st| st.word() == s)
    }

    /// When a parent folds its children it shows the most urgent of their states.
    pub fn worst(a: Status, b: Status) -> Status {
        a.min(b)
    }
}

/// What a blocked record waits for, and so which action answers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Permission,
    Question,
    Auth,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Permission => "permission",
            Kind::Question => "question",
            Kind::Auth => "auth",
        }
    }

    /// The verb a person answers it with.
    pub fn verb(self) -> &'static str {
        match self {
            Kind::Permission => "Approve",
            Kind::Question => "Answer",
            Kind::Auth => "Sign in",
        }
    }
}

/// Bytes the protocol allows in a title and a message.
pub const TITLE_MAX: usize = 192;
pub const MSG_MAX: usize = 2048;

/// One record.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    /// A path, such as `ledger/412/ci/test`.
    pub id: String,
    /// Who reports it: `mek`, `claude-code`, `cargo`.
    pub app: String,
    pub state: Status,
    /// Only for `blocked`.
    pub kind: Option<Kind>,
    /// 0 to 100.
    pub progress: Option<u8>,
    pub title: Option<String>,
    pub msg: Option<String>,
}

impl Record {
    pub fn new(id: &str, app: &str, state: Status) -> Self {
        Self { id: id.to_string(), app: app.to_string(), state, kind: None, progress: None, title: None, msg: None }
    }

    pub fn blocked(id: &str, app: &str, kind: Kind) -> Self {
        Self { kind: Some(kind), ..Self::new(id, app, Status::Blocked) }
    }

    pub fn title(mut self, t: &str) -> Self {
        self.title = Some(clean(t, TITLE_MAX));
        self
    }

    pub fn msg(mut self, m: &str) -> Self {
        self.msg = Some(clean(m, MSG_MAX));
        self
    }

    pub fn progress(mut self, p: u8) -> Self {
        self.progress = Some(p.min(100));
        self
    }

    /// Whether the record needs a person: blocked, which is what the inbox shows.
    pub fn needs_you(&self) -> bool {
        self.state == Status::Blocked
    }

    /// Whether `self` is `path` or under it.
    pub fn under(&self, path: &str) -> bool {
        under(&self.id, path)
    }
}

/// Whether `id` is `path` or one of its children, by whole segments.
pub fn under(id: &str, path: &str) -> bool {
    id == path || (id.len() > path.len() && id.starts_with(path) && id.as_bytes().get(path.len()) == Some(&b'/'))
}

/// The first `depth` segments of a path.
pub fn prefix(id: &str, depth: usize) -> &str {
    let mut end = 0;
    for (n, seg) in id.split('/').enumerate() {
        if n == depth {
            break;
        }
        end += if n == 0 { seg.len() } else { seg.len() + 1 };
    }
    &id[..end]
}

/// Plain text as the protocol wants it: no control, bidi or invisible characters, at most `max`
/// bytes, cut on a character boundary.
pub fn clean(s: &str, max: usize) -> String {
    let mut out = String::with_capacity(s.len().min(max));
    for c in s.chars() {
        let bad = c.is_control()
            || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' | '\u{00AD}' | '\u{180E}');
        if bad {
            continue;
        }
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    out
}

/// Records folded into their parent at `depth` segments: the parent's path, its children, and
/// the most urgent state among them.
#[derive(Clone, Debug, PartialEq)]
pub struct Rollup {
    pub path: String,
    pub members: Vec<usize>,
    pub state: Status,
}

/// Folds records into their parents at `depth`, in the order each parent first appears.
pub fn rollup(records: &[Record], depth: usize) -> Vec<Rollup> {
    let mut out: Vec<Rollup> = Vec::new();
    for (i, r) in records.iter().enumerate() {
        let p = prefix(&r.id, depth);
        match out.iter_mut().find(|u| u.path == p) {
            Some(u) => {
                u.members.push(i);
                u.state = Status::worst(u.state, r.state);
            }
            None => out.push(Rollup { path: p.to_string(), members: vec![i], state: r.state }),
        }
    }
    out
}

/// Clears `path`: removes it and every record under it.
pub fn clear(records: &mut Vec<Record>, path: &str) {
    records.retain(|r| !r.under(path));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_round_trip_and_rank() {
        for st in Status::ALL {
            assert_eq!(Status::parse(st.word()), Some(st));
        }
        assert_eq!(Status::parse("red"), None);
        assert_eq!(Status::worst(Status::Done, Status::Error), Status::Error);
        assert_eq!(Status::worst(Status::Blocked, Status::Error), Status::Blocked);
    }

    #[test]
    fn paths_fold_by_whole_segments() {
        assert!(under("ledger/main/ci/test", "ledger/main"));
        assert!(under("ledger/main", "ledger/main"));
        assert!(!under("ledger/mainline", "ledger/main"));
        assert_eq!(prefix("ledger/412/ci/test", 2), "ledger/412");
        assert_eq!(prefix("ledger", 3), "ledger");
    }

    #[test]
    fn forty_red_jobs_are_one_record() {
        let mut rs: Vec<Record> = (0..40).map(|i| Record::new(&format!("ledger/main/run-{i}/test"), "mek", Status::Error)).collect();
        rs.push(Record::new("ledger/412/ci", "mek", Status::Done));
        let u = rollup(&rs, 2);
        assert_eq!(u.len(), 2);
        assert_eq!(u[0].path, "ledger/main");
        assert_eq!(u[0].members.len(), 40);
        assert_eq!(u[0].state, Status::Error);
        clear(&mut rs, "ledger/main");
        assert_eq!(rs.len(), 1);
    }

    #[test]
    fn text_is_plain_and_capped() {
        assert_eq!(clean("a\u{202E}b\u{200B}c\nd\x1b[31m", 100), "abcd[31m");
        let long = "é".repeat(200);
        let c = clean(&long, TITLE_MAX);
        assert!(c.len() <= TITLE_MAX && c.len() == 192);
        let r = Record::blocked("ledger/412/review", "mek", Kind::Permission).title(&"x".repeat(500)).progress(250);
        assert_eq!(r.title.as_deref().map(str::len), Some(TITLE_MAX));
        assert_eq!(r.progress, Some(100));
        assert!(r.needs_you());
        assert_eq!(Kind::Question.verb(), "Answer");
    }
}

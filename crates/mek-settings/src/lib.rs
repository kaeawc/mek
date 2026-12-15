//! Settings: one model for every feature that has one (docs/settings.md).
//!
//! Three layers, the later one winning: the server's default (every key has one), the repository's
//! `mek.toml`, and the CR's `Mek-*` trailers. [`Settings::get`] returns the value with the layer it
//! came from.
//!
//! Each key has a [`Key::scope`]: the layers allowed to set it. A value from a layer outside the scope
//! is ignored and reported as a [`Warning`]. The CR is the author's
//! text, so a trailer that is unknown, malformed or repeated is skipped with a warning too. A typo in
//! `mek.toml` is the maintainers' own: an unknown key or value there is an [`Error`]. Input over a
//! limit is refused ([`MAX_FILE_BYTES`], [`MAX_MESSAGE_BYTES`], [`MAX_TRAILERS`]).
#![deny(clippy::arithmetic_side_effects)]

use std::collections::BTreeMap;
use std::fmt;

/// The file in the repository's root that overrides the server's defaults.
pub const REPOSITORY_FILE: &str = "mek.toml";

/// The table in [`REPOSITORY_FILE`] that holds the settings.
const TABLE: &str = "settings";

/// What a trailer's name starts with.
const TRAILER_PREFIX: &str = "mek-";

/// The largest `mek.toml` read; a larger one is an error.
pub const MAX_FILE_BYTES: usize = 16 * 1024;

/// The longest CR description scanned; for a longer one the CR layer is ignored with a warning.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;

/// The most `mek-*` lines in the last paragraph; with more, the CR layer is ignored with a warning.
pub const MAX_TRAILERS: usize = 32;

/// A setting. A new one is a variant here, a line in [`Key::ALL`] and its three methods.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Key {
    /// Whether a result from the owner's own machine counts.
    Trust,
    /// Only in tests: a setting any layer may set, to check the layers' order.
    #[cfg(test)]
    Sample,
    /// Only in tests: a setting the CR may not set, to check the scope rules.
    #[cfg(test)]
    Fixed,
}

impl Key {
    #[cfg(not(test))]
    pub const ALL: &'static [Key] = &[Key::Trust];
    #[cfg(test)]
    pub const ALL: &'static [Key] = &[Key::Trust, Key::Sample, Key::Fixed];

    /// The name in `mek.toml`.
    pub fn name(self) -> &'static str {
        match self {
            Key::Trust => "trust",
            #[cfg(test)]
            Key::Sample => "sample",
            #[cfg(test)]
            Key::Fixed => "fixed",
        }
    }

    /// The trailer's name, as written in a commit message.
    pub fn trailer(self) -> &'static str {
        match self {
            Key::Trust => "Mek-Trust",
            #[cfg(test)]
            Key::Sample => "Mek-Sample",
            #[cfg(test)]
            Key::Fixed => "Mek-Fixed",
        }
    }

    /// The values the setting accepts, the most restrictive first: it is the server's default and
    /// what a read falls back to.
    pub fn choices(self) -> &'static [&'static str] {
        match self {
            Key::Trust => &["remote", "local"],
            #[cfg(test)]
            Key::Sample => &["a", "b"],
            #[cfg(test)]
            Key::Fixed => &["a", "b"],
        }
    }

    /// The layers allowed to set the setting. The server may set every key.
    pub fn scope(self) -> &'static [Source] {
        match self {
            // Decided in #98: a CR may set trust either way. A fork's trailers are never read (`Change::fork`).
            Key::Trust => &[Source::Server, Source::Repository, Source::Cr],
            #[cfg(test)]
            Key::Sample => &[Source::Server, Source::Repository, Source::Cr],
            #[cfg(test)]
            Key::Fixed => &[Source::Server, Source::Repository],
        }
    }

    fn parse(self, layer: Source, raw: &str) -> Result<Value, Error> {
        let raw = raw.trim();
        match self.choices().iter().find(|c| **c == raw) {
            Some(c) => Ok(Value(c)),
            None => Err(Error::BadValue { layer, key: self.name(), value: raw.to_owned(), allowed: self.choices().join(", ") }),
        }
    }
}

/// A value one of the key's [`Key::choices`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Value(&'static str);

impl Value {
    pub fn as_str(self) -> &'static str {
        self.0
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// Where a value came from. Declared lowest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Source {
    Server,
    Repository,
    Cr,
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Source::Server => "server",
            Source::Repository => "repository",
            Source::Cr => "CR",
        })
    }
}

/// A setting's value and the layer that decided it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub value: Value,
    pub source: Source,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("{layer}: unknown setting `{key}` (known: {known})")]
    UnknownKey { layer: Source, key: String, known: String },
    #[error("{layer}: `{key}` can't be `{value}` (allowed: {allowed})")]
    BadValue { layer: Source, key: &'static str, value: String, allowed: String },
    #[error("{layer}: `{key}` is set twice")]
    Duplicate { layer: Source, key: &'static str },
    #[error("{layer}: `{key}` must be a string")]
    NotAString { layer: Source, key: String },
    #[error("{layer}: `{key}` is not a table of settings; settings go under [{TABLE}]")]
    UnknownTable { layer: Source, key: String },
    #[error("{layer}: {message}")]
    Syntax { layer: Source, message: String },
    #[error("server: no default for `{0}`")]
    NoDefault(&'static str),
    #[error("{layer}: `{key}` can't be set here (allowed: {allowed})")]
    NotAllowed { layer: Source, key: &'static str, allowed: String },
    #[error("{layer}: {what} is {len} bytes, over the limit of {limit}")]
    TooLarge { layer: Source, what: &'static str, len: usize, limit: usize },
    #[error("{expected} layer given as {got}")]
    WrongLayer { expected: Source, got: Source },
}

/// Something in a layer that was ignored. The rest of the layer is still read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    pub layer: Source,
    pub message: String,
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.layer, self.message)
    }
}

/// The settings one layer sets, and what it ignored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layer {
    source: Source,
    values: BTreeMap<Key, Value>,
    warnings: Vec<Warning>,
}

impl Layer {
    pub fn new(source: Source) -> Layer {
        Layer { source, values: BTreeMap::new(), warnings: Vec::new() }
    }

    pub fn source(&self) -> Source {
        self.source
    }

    /// Sets `key` from text as the layer would read it: an error if it isn't one of the choices, is
    /// set twice, or this layer isn't in the key's [`Key::scope`].
    pub fn set(&mut self, key: Key, raw: &str) -> Result<(), Error> {
        let layer = self.source;
        if !key.scope().contains(&layer) {
            return Err(Error::NotAllowed {
                layer,
                key: key.name(),
                allowed: key.scope().iter().map(Source::to_string).collect::<Vec<_>>().join(", "),
            });
        }
        let value = key.parse(layer, raw)?;
        if self.values.contains_key(&key) {
            return Err(Error::Duplicate { layer, key: key.name() });
        }
        self.values.insert(key, value);
        Ok(())
    }

    pub fn get(&self, key: Key) -> Option<Value> {
        self.values.get(&key).copied()
    }

    /// What was ignored while reading the layer.
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    fn warn(&mut self, message: String) {
        self.warnings.push(Warning { layer: self.source, message });
    }

    /// Reads [`REPOSITORY_FILE`]'s text, which must come from the base branch, never from a fork's
    /// change. An empty file sets nothing; a setting outside its scope is ignored with a warning.
    pub fn from_repository_file(text: &str) -> Result<Layer, Error> {
        let layer = Source::Repository;
        if text.len() > MAX_FILE_BYTES {
            return Err(Error::TooLarge { layer, what: REPOSITORY_FILE, len: text.len(), limit: MAX_FILE_BYTES });
        }
        let doc: toml::Table = text.parse().map_err(|e: toml::de::Error| Error::Syntax { layer, message: e.message().to_owned() })?;
        let mut out = Layer::new(layer);
        for (name, item) in &doc {
            if name != TABLE {
                return Err(Error::UnknownTable { layer, key: name.clone() });
            }
            let toml::Value::Table(settings) = item else {
                return Err(Error::UnknownTable { layer, key: name.clone() });
            };
            for (name, item) in settings {
                let key = lookup(layer, name, |k| k.name() == name)?;
                let toml::Value::String(raw) = item else {
                    return Err(Error::NotAString { layer, key: name.clone() });
                };
                match out.set(key, raw) {
                    Err(e @ Error::NotAllowed { .. }) => out.warn(format!("{e}; ignored")),
                    other => other?,
                }
            }
        }
        Ok(out)
    }

    /// Reads the `Mek-*` trailers of a commit message: those in its last paragraph, which is not
    /// its first. Other trailers (`Co-Authored-By`) are not ours and pass. The author is not trusted:
    /// a `mek-*` line that is unknown, malformed, repeated or outside its key's scope is skipped
    /// with a warning, and a message or paragraph over the limits is ignored whole.
    pub fn from_commit_message(message: &str) -> Layer {
        let mut out = Layer::new(Source::Cr);
        if message.len() > MAX_MESSAGE_BYTES {
            out.warn(format!(
                "the description is {} bytes, over the limit of {MAX_MESSAGE_BYTES}; its trailers are ignored",
                message.len()
            ));
            return out;
        }
        let message = message.replace("\r\n", "\n");
        let Some((_, last)) = message.trim_end().rsplit_once("\n\n") else {
            return out;
        };
        let ours = |line: &&str| line.split_once(':').is_some_and(|(n, _)| n.trim().to_ascii_lowercase().starts_with(TRAILER_PREFIX));
        let count = last.lines().filter(ours).count();
        if count > MAX_TRAILERS {
            out.warn(format!("{count} `{TRAILER_PREFIX}*` lines, over the limit of {MAX_TRAILERS}; its trailers are ignored"));
            return out;
        }
        for line in last.lines().filter(ours) {
            let Some((name, raw)) = line.split_once(':') else { continue };
            let name = name.trim();
            let result = lookup(Source::Cr, name, |k| k.trailer().eq_ignore_ascii_case(name)).and_then(|key| out.set(key, raw));
            if let Err(e) = result {
                out.warn(format!("`{name}` skipped: {e}"));
            }
        }
        out
    }
}

fn lookup(layer: Source, name: &str, is: impl Fn(Key) -> bool) -> Result<Key, Error> {
    Key::ALL.iter().copied().find(|k| is(*k)).ok_or_else(|| Error::UnknownKey {
        layer,
        key: name.to_owned(),
        known: Key::ALL.iter().map(|k| if layer == Source::Cr { k.trailer() } else { k.name() }).collect::<Vec<_>>().join(", "),
    })
}

/// What one change brings to a read.
#[derive(Clone, Copy, Debug)]
pub struct Change<'a> {
    /// [`REPOSITORY_FILE`] as it is on the repository's base branch, if it has one. Never the
    /// change's own copy: a fork's pull request could edit it.
    pub repository_file: Option<&'a str>,
    /// The CR's commit message.
    pub message: &'a str,
    /// Whether the change comes from a fork. A fork's message is its author's, so its trailers are
    /// ignored: a fork can't set a setting for itself.
    pub fork: bool,
}

/// The three layers for one CR in one repository.
#[derive(Clone, Debug)]
pub struct Settings {
    server: Layer,
    repository: Layer,
    cr: Layer,
}

impl Settings {
    /// The server's own defaults: every [`Key`] has one, and it is the most restrictive choice.
    pub fn builtin_server() -> Layer {
        let mut l = Layer::new(Source::Server);
        for key in Key::ALL {
            l.values.insert(*key, Value(key.choices()[0]));
        }
        l
    }

    /// Reads the repository's file and the CR's message for `change`, over `server`'s defaults.
    /// What a layer ignored is in [`Settings::warnings`].
    pub fn read(server: Layer, change: Change<'_>) -> Result<Settings, Error> {
        let repository = match change.repository_file {
            Some(text) => Layer::from_repository_file(text)?,
            None => Layer::new(Source::Repository),
        };
        let mut cr = Layer::from_commit_message(change.message);
        if change.fork {
            if !cr.values.is_empty() {
                cr.warn("the change is from a fork: its trailers are ignored".to_owned());
            }
            cr.values.clear();
        }
        Settings::new(server, repository, cr)
    }

    /// `server` must set every key: a missing default is an error here, not at a read. Each layer
    /// must be the one it is passed as.
    pub fn new(server: Layer, repository: Layer, cr: Layer) -> Result<Settings, Error> {
        for (expected, layer) in [(Source::Server, &server), (Source::Repository, &repository), (Source::Cr, &cr)] {
            if layer.source != expected {
                return Err(Error::WrongLayer { expected, got: layer.source });
            }
        }
        if let Some(k) = Key::ALL.iter().find(|k| server.get(**k).is_none()) {
            return Err(Error::NoDefault(k.name()));
        }
        Ok(Settings { server, repository, cr })
    }

    /// Everything the layers ignored, lowest layer first.
    pub fn warnings(&self) -> impl Iterator<Item = &Warning> {
        [&self.server, &self.repository, &self.cr].into_iter().flat_map(|l| l.warnings.iter())
    }

    /// The CR's value if it set one, else the repository's, else the server's. A layer outside the
    /// key's scope never counts, whatever it holds.
    pub fn get(&self, key: Key) -> Resolved {
        let layers = [(Source::Cr, &self.cr), (Source::Repository, &self.repository)];
        for (source, layer) in layers {
            if !key.scope().contains(&source) {
                continue;
            }
            if let Some(value) = layer.get(key) {
                return Resolved { value, source };
            }
        }
        // `new` checked it; the fallback is the most restrictive choice.
        let value = self.server.get(key).unwrap_or(Value(key.choices()[0]));
        Resolved { value, source: Source::Server }
    }

    /// Whether a result from the owner's own machine counts.
    pub fn trust_local(&self) -> (bool, Source) {
        let r = self.get(Key::Trust);
        (r.value.as_str() == "local", r.source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(text: &str) -> Layer {
        Layer::from_repository_file(text).expect("a value")
    }

    fn cr(message: &str) -> Layer {
        Layer::from_commit_message(message)
    }

    fn settings(repository: Layer, cr: Layer) -> Settings {
        Settings::new(Settings::builtin_server(), repository, cr).expect("a value")
    }

    fn empty(source: Source) -> Layer {
        Layer::new(source)
    }

    fn get(s: &Settings, key: Key) -> (&'static str, Source) {
        let r = s.get(key);
        (r.value.as_str(), r.source)
    }

    fn trust(s: &Settings) -> (&'static str, Source) {
        get(s, Key::Trust)
    }

    const LOCAL_FILE: &str = "[settings]\ntrust = \"local\"\n";

    fn read(file: Option<&str>, message: &str, fork: bool) -> Settings {
        Settings::read(Settings::builtin_server(), Change { repository_file: file, message, fork }).expect("a value")
    }

    #[test]
    fn the_server_decides_when_nothing_overrides_it() {
        let s = settings(empty(Source::Repository), empty(Source::Cr));
        assert_eq!(trust(&s), ("remote", Source::Server));
        assert_eq!(s.trust_local(), (false, Source::Server));
    }

    #[test]
    fn the_default_of_every_key_is_its_most_restrictive_choice() {
        for key in Key::ALL {
            assert_eq!(Settings::builtin_server().get(*key).expect("a value").as_str(), key.choices()[0]);
        }
        assert_eq!(Key::Trust.choices()[0], "remote");
    }

    #[test]
    fn the_repository_wins_over_the_server() {
        let s = settings(repo(LOCAL_FILE), empty(Source::Cr));
        assert_eq!(trust(&s), ("local", Source::Repository));
        assert_eq!(s.trust_local(), (true, Source::Repository));
        assert_eq!(s.warnings().count(), 0);
    }

    #[test]
    fn the_cr_wins_over_the_repository_and_the_server_for_a_key_it_may_set() {
        let s = settings(repo("[settings]\nsample = \"a\"\n"), cr("Land it\n\nBody\n\nMek-Sample: b\n"));
        assert_eq!(get(&s, Key::Sample), ("b", Source::Cr));
        let s = settings(repo("[settings]\nsample = \"b\"\n"), empty(Source::Cr));
        assert_eq!(get(&s, Key::Sample), ("b", Source::Repository));
    }

    #[test]
    fn a_cr_can_set_trust_either_way() {
        // Decided in #98.
        let up = read(None, "Land it\n\nMek-Trust: local\n", false);
        assert_eq!(trust(&up), ("local", Source::Cr));
        assert_eq!(up.trust_local(), (true, Source::Cr));
        assert_eq!(up.warnings().count(), 0);
        let down = read(Some(LOCAL_FILE), "Land it\n\nMek-Trust: remote\n", false);
        assert_eq!(trust(&down), ("remote", Source::Cr));
        assert_eq!(down.trust_local(), (false, Source::Cr));
        assert_eq!(down.warnings().count(), 0);
        assert!(empty(Source::Cr).set(Key::Trust, "local").is_ok());
    }

    #[test]
    fn a_malformed_trust_in_a_cr_is_refused() {
        let layer = cr("Land it\n\nMek-Trust: maybe\n");
        assert_eq!(layer.get(Key::Trust), None);
        assert_eq!(layer.warnings().len(), 1);
        let s = read(Some(LOCAL_FILE), "Land it\n\nMek-Trust: maybe\n", false);
        assert_eq!(trust(&s), ("local", Source::Repository));
        assert_eq!(s.warnings().count(), 1);
        assert!(matches!(empty(Source::Cr).set(Key::Trust, "maybe"), Err(Error::BadValue { .. })));
    }

    #[test]
    fn a_cr_cannot_set_what_is_outside_its_scope() {
        let layer = cr("Land it\n\nMek-Fixed: b\n");
        assert_eq!(layer.get(Key::Fixed), None);
        assert_eq!(layer.warnings().len(), 1);
        assert!(layer.warnings()[0].message.contains("can't be set here (allowed: server, repository)"), "{:?}", layer.warnings());
        let s = settings(repo("[settings]\nfixed = \"b\"\n"), layer);
        assert_eq!(get(&s, Key::Fixed), ("b", Source::Repository));
        // Even a layer built by hand can't smuggle it in.
        let mut forged = empty(Source::Cr);
        forged.values.insert(Key::Fixed, Value("b"));
        assert_eq!(get(&settings(empty(Source::Repository), forged), Key::Fixed), ("a", Source::Server));
        assert!(matches!(empty(Source::Cr).set(Key::Fixed, "b"), Err(Error::NotAllowed { .. })));
    }

    #[test]
    fn a_layer_given_as_the_wrong_source_is_refused() {
        let wrong = Settings::new(Settings::builtin_server(), empty(Source::Cr), empty(Source::Cr)).expect_err("an error");
        assert_eq!(wrong, Error::WrongLayer { expected: Source::Repository, got: Source::Cr });
    }

    #[test]
    fn a_fork_gets_no_trailers() {
        let s = read(None, "S\n\nMek-Trust: local\nMek-Sample: b\n", true);
        assert_eq!(trust(&s), ("remote", Source::Server));
        assert_eq!(get(&s, Key::Sample), ("a", Source::Server));
        assert!(s.warnings().any(|w| w.message.contains("fork")));
        // The same message from the repository itself counts.
        let s = read(None, "S\n\nMek-Trust: local\nMek-Sample: b\n", false);
        assert_eq!(trust(&s), ("local", Source::Cr));
        assert_eq!(get(&s, Key::Sample), ("b", Source::Cr));
        // A fork that says nothing has nothing to warn about.
        assert_eq!(read(None, "S\n\nbody\n", true).warnings().count(), 0);
    }

    #[test]
    fn a_layer_that_is_silent_lets_the_one_below_through() {
        let s = settings(repo("# nothing\n"), cr("Subject\n\nBody only\n"));
        assert_eq!(trust(&s), ("remote", Source::Server));
        let s = settings(repo(LOCAL_FILE), cr("Subject\n\nCo-Authored-By: Someone <a@b.c>\n"));
        assert_eq!(trust(&s), ("local", Source::Repository));
        assert_eq!(s.warnings().count(), 0);
    }

    #[test]
    fn a_server_without_a_default_is_refused() {
        let e = Settings::new(empty(Source::Server), empty(Source::Repository), empty(Source::Cr)).expect_err("an error");
        assert_eq!(e, Error::NoDefault("trust"));
    }

    #[test]
    fn the_repository_file_rejects_what_it_does_not_know() {
        let e = Layer::from_repository_file("[settings]\ntrsut = \"local\"\n").expect_err("an error");
        assert!(matches!(&e, Error::UnknownKey { layer: Source::Repository, key, .. } if key == "trsut"));
        assert!(e.to_string().contains("known: trust"), "{e}");
        let e = Layer::from_repository_file("trust = \"local\"\n").expect_err("an error");
        assert!(matches!(e, Error::UnknownTable { .. }), "{e}");
        let e = Layer::from_repository_file("[other]\na = 1\n").expect_err("an error");
        assert!(matches!(e, Error::UnknownTable { .. }), "{e}");
    }

    #[test]
    fn the_repository_file_rejects_malformed_values() {
        let e = Layer::from_repository_file("[settings]\ntrust = \"maybe\"\n").expect_err("an error");
        assert_eq!(e.to_string(), "repository: `trust` can't be `maybe` (allowed: remote, local)");
        let e = Layer::from_repository_file("[settings]\ntrust = true\n").expect_err("an error");
        assert!(matches!(e, Error::NotAString { .. }), "{e}");
        let e = Layer::from_repository_file("[settings\n").expect_err("an error");
        assert!(matches!(e, Error::Syntax { layer: Source::Repository, .. }), "{e}");
        // TOML itself refuses a repeated key.
        let e = Layer::from_repository_file("[settings]\ntrust = \"local\"\ntrust = \"remote\"\n");
        assert!(matches!(e, Err(Error::Syntax { .. })));
    }

    #[test]
    fn a_trailer_that_is_unknown_or_malformed_is_skipped_with_a_warning() {
        let l = cr("S\n\nMek-Trsut: local\nMek-Sample: b\n");
        assert_eq!(l.get(Key::Sample).expect("a value").as_str(), "b");
        assert_eq!(l.warnings().len(), 1);
        assert!(l.warnings()[0].message.contains("unknown setting `Mek-Trsut`"), "{:?}", l.warnings());
        assert!(l.warnings()[0].message.contains("known: Mek-Trust, Mek-Sample"), "{:?}", l.warnings());
        let l = cr("S\n\nMek-Sample: sometimes\nMek-Sample:\n");
        assert_eq!(l.get(Key::Sample), None);
        assert_eq!(l.warnings().len(), 2);
        assert_eq!(l.warnings()[0].to_string(), "CR: `Mek-Sample` skipped: CR: `sample` can't be `sometimes` (allowed: a, b)");
        // Set twice: the first stands.
        let l = cr("S\n\nMek-Sample: a\nMek-Sample: b\n");
        assert_eq!(l.get(Key::Sample).expect("a value").as_str(), "a");
        assert!(l.warnings()[0].message.contains("set twice"), "{:?}", l.warnings());
    }

    #[test]
    fn prose_in_the_last_paragraph_does_not_fail_the_read() {
        let s = read(None, "S\n\nSee below.\nmek-foo: see the docs\nMek-Sample: b\nmek-bar baz: x\n", false);
        assert_eq!(get(&s, Key::Sample), ("b", Source::Cr));
        assert_eq!(s.warnings().count(), 2);
        let l = cr("S\n\nmek-foo: see the docs\n");
        assert_eq!(l.get(Key::Trust), None);
        assert_eq!(l.warnings().len(), 1);
    }

    #[test]
    fn trailers_are_read_the_way_git_reads_them() {
        // Case of the name and of line endings don't matter; spaces around the value neither.
        assert_eq!(cr("S\r\n\r\nmek-sample:   b \r\n").get(Key::Sample).expect("a value").as_str(), "b");
        // Only the last paragraph counts, and not the subject's.
        assert_eq!(cr("S\n\nMek-Sample: b\n\nbody\n").get(Key::Sample), None);
        assert_eq!(cr("Mek-Sample: b\n").get(Key::Sample), None);
        assert_eq!(cr("").get(Key::Sample), None);
    }

    #[test]
    fn input_over_a_limit_is_ignored() {
        // The file: an error naming the limit.
        let big = format!("[settings]\n# {}\n", "x".repeat(MAX_FILE_BYTES));
        let e = Layer::from_repository_file(&big).expect_err("an error");
        assert!(matches!(e, Error::TooLarge { layer: Source::Repository, limit: MAX_FILE_BYTES, .. }), "{e}");
        assert!(Layer::from_repository_file(&format!("# {}\n", "x".repeat(MAX_FILE_BYTES - 3))).is_ok());
        // The description: no trailer is read, one warning.
        let long = format!("S\n\n{}\n\nMek-Sample: b\n", "x".repeat(MAX_MESSAGE_BYTES));
        let l = cr(&long);
        assert_eq!(l.get(Key::Sample), None);
        assert_eq!(l.warnings().len(), 1);
        assert!(l.warnings()[0].message.contains("over the limit"), "{:?}", l.warnings());
        // The trailers: the limit itself still reads, one more doesn't.
        let lines = |n: usize| format!("S\n\n{}", "Mek-Sample: b\n".repeat(n));
        let l = cr(&lines(MAX_TRAILERS + 1));
        assert_eq!(l.get(Key::Sample), None);
        assert_eq!(l.warnings().len(), 1);
        assert_eq!(cr(&lines(MAX_TRAILERS)).warnings().len(), MAX_TRAILERS - 1);
    }

    #[test]
    fn every_key_round_trips_through_each_layer_that_may_set_it() {
        for key in Key::ALL {
            for choice in key.choices() {
                let file = format!("[{TABLE}]\n{} = \"{choice}\"\n", key.name());
                let msg = format!("S\n\n{}: {choice}\n", key.trailer());
                assert_eq!(key.scope().contains(&Source::Repository), repo(&file).get(*key).is_some());
                assert_eq!(key.scope().contains(&Source::Cr), cr(&msg).get(*key).is_some());
            }
            assert!(Settings::builtin_server().get(*key).is_some(), "{key:?} has no default");
        }
    }
}

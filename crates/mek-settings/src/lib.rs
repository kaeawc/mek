//! Settings: one model for every feature that has one (docs/settings.md).
//!
//! Three layers, the later one winning: the server's default (every key has one), the repository's
//! `mek.toml`, and the CR's `Mek-*` trailers. [`Settings::get`] returns the value with the layer it
//! came from. Unknown keys and values outside a key's choices are errors in every layer, never
//! ignored: a typo in `mek.toml` must not leave a repository on a default it believes it changed.
#![deny(clippy::arithmetic_side_effects)]

use std::collections::BTreeMap;
use std::fmt;

/// The file in the repository's root that overrides the server's defaults.
pub const REPOSITORY_FILE: &str = "mek.toml";

/// The table in [`REPOSITORY_FILE`] that holds the settings.
const TABLE: &str = "settings";

/// What a trailer's name starts with.
const TRAILER_PREFIX: &str = "mek-";

/// A setting. A new one is a variant here, a line in [`Key::ALL`] and its three methods.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Key {
    /// Whether a result from the owner's own machine counts.
    Trust,
}

impl Key {
    pub const ALL: &'static [Key] = &[Key::Trust];

    /// The name in `mek.toml`.
    pub fn name(self) -> &'static str {
        match self {
            Key::Trust => "trust",
        }
    }

    /// The trailer's name, as written in a commit message.
    pub fn trailer(self) -> &'static str {
        match self {
            Key::Trust => "Mek-Trust",
        }
    }

    /// The values the setting accepts.
    pub fn choices(self) -> &'static [&'static str] {
        match self {
            Key::Trust => &["local", "remote"],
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
}

/// The settings one layer sets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layer(BTreeMap<Key, Value>);

impl Layer {
    /// Sets `key` from text as the layer would read it: an error if it isn't one of the choices.
    pub fn set(&mut self, layer: Source, key: Key, raw: &str) -> Result<(), Error> {
        let value = key.parse(layer, raw)?;
        if self.0.insert(key, value).is_some() {
            return Err(Error::Duplicate { layer, key: key.name() });
        }
        Ok(())
    }

    pub fn get(&self, key: Key) -> Option<Value> {
        self.0.get(&key).copied()
    }

    /// Reads [`REPOSITORY_FILE`]'s text. An empty file sets nothing.
    pub fn from_repository_file(text: &str) -> Result<Layer, Error> {
        let layer = Source::Repository;
        let doc: toml::Table = text.parse().map_err(|e: toml::de::Error| Error::Syntax { layer, message: e.message().to_owned() })?;
        let mut out = Layer::default();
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
                out.set(layer, key, raw)?;
            }
        }
        Ok(out)
    }

    /// Reads the `Mek-*` trailers of a commit message: those in its last paragraph, which is not
    /// its first. Other trailers (`Co-Authored-By`) are not ours and pass.
    pub fn from_commit_message(message: &str) -> Result<Layer, Error> {
        let layer = Source::Cr;
        let message = message.replace("\r\n", "\n");
        let mut out = Layer::default();
        let Some((_, last)) = message.trim_end().rsplit_once("\n\n") else {
            return Ok(out);
        };
        for line in last.lines() {
            let Some((name, raw)) = line.split_once(':') else { continue };
            let name = name.trim();
            if !name.to_ascii_lowercase().starts_with(TRAILER_PREFIX) {
                continue;
            }
            let key = lookup(layer, name, |k| k.trailer().eq_ignore_ascii_case(name))?;
            out.set(layer, key, raw)?;
        }
        Ok(out)
    }
}

fn lookup(layer: Source, name: &str, is: impl Fn(Key) -> bool) -> Result<Key, Error> {
    Key::ALL.iter().copied().find(|k| is(*k)).ok_or_else(|| Error::UnknownKey {
        layer,
        key: name.to_owned(),
        known: Key::ALL.iter().map(|k| if layer == Source::Cr { k.trailer() } else { k.name() }).collect::<Vec<_>>().join(", "),
    })
}

/// The three layers for one CR in one repository.
#[derive(Clone, Debug)]
pub struct Settings {
    server: Layer,
    repository: Layer,
    cr: Layer,
}

impl Settings {
    /// The server's own defaults: every [`Key`] has one, and it is the safest choice.
    pub fn builtin_server() -> Layer {
        let mut l = Layer::default();
        // Safe by default: only a result from a machine mek started counts.
        l.0.insert(Key::Trust, Value("remote"));
        l
    }

    /// `server` must set every key: a missing default is an error here, not at a read.
    pub fn new(server: Layer, repository: Layer, cr: Layer) -> Result<Settings, Error> {
        if let Some(k) = Key::ALL.iter().find(|k| server.get(**k).is_none()) {
            return Err(Error::NoDefault(k.name()));
        }
        Ok(Settings { server, repository, cr })
    }

    /// The CR's value if it set one, else the repository's, else the server's.
    pub fn get(&self, key: Key) -> Resolved {
        let layers = [(Source::Cr, &self.cr), (Source::Repository, &self.repository)];
        for (source, layer) in layers {
            if let Some(value) = layer.get(key) {
                return Resolved { value, source };
            }
        }
        // `new` checked it.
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
        Layer::from_commit_message(message).expect("a value")
    }

    fn settings(repository: Layer, cr: Layer) -> Settings {
        Settings::new(Settings::builtin_server(), repository, cr).expect("a value")
    }

    fn trust(s: &Settings) -> (&'static str, Source) {
        let r = s.get(Key::Trust);
        (r.value.as_str(), r.source)
    }

    const LOCAL_FILE: &str = "[settings]\ntrust = \"local\"\n";

    #[test]
    fn the_server_decides_when_nothing_overrides_it() {
        let s = settings(Layer::default(), Layer::default());
        assert_eq!(trust(&s), ("remote", Source::Server));
        assert_eq!(s.trust_local(), (false, Source::Server));
    }

    #[test]
    fn the_repository_wins_over_the_server() {
        let s = settings(repo(LOCAL_FILE), Layer::default());
        assert_eq!(trust(&s), ("local", Source::Repository));
        assert_eq!(s.trust_local(), (true, Source::Repository));
    }

    #[test]
    fn the_cr_wins_over_the_repository_and_the_server() {
        let s = settings(repo(LOCAL_FILE), cr("Land it\n\nBody\n\nMek-Trust: remote\n"));
        assert_eq!(trust(&s), ("remote", Source::Cr));
        let s = settings(Layer::default(), cr("Land it\n\nMek-Trust: local\n"));
        assert_eq!(trust(&s), ("local", Source::Cr));
    }

    #[test]
    fn a_layer_that_is_silent_lets_the_one_below_through() {
        let s = settings(repo("# nothing\n"), cr("Subject\n\nBody only\n"));
        assert_eq!(trust(&s), ("remote", Source::Server));
        let s = settings(repo(LOCAL_FILE), cr("Subject\n\nCo-Authored-By: Someone <a@b.c>\n"));
        assert_eq!(trust(&s), ("local", Source::Repository));
    }

    #[test]
    fn a_server_without_a_default_is_refused() {
        let e = Settings::new(Layer::default(), Layer::default(), Layer::default()).expect_err("an error");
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
        assert_eq!(e.to_string(), "repository: `trust` can't be `maybe` (allowed: local, remote)");
        let e = Layer::from_repository_file("[settings]\ntrust = true\n").expect_err("an error");
        assert!(matches!(e, Error::NotAString { .. }), "{e}");
        let e = Layer::from_repository_file("[settings\n").expect_err("an error");
        assert!(matches!(e, Error::Syntax { layer: Source::Repository, .. }), "{e}");
        // TOML itself refuses a repeated key.
        let e = Layer::from_repository_file("[settings]\ntrust = \"local\"\ntrust = \"remote\"\n");
        assert!(matches!(e, Err(Error::Syntax { .. })));
    }

    #[test]
    fn a_trailer_rejects_what_it_does_not_know() {
        let e = Layer::from_commit_message("S\n\nMek-Trsut: local\n").expect_err("an error");
        assert!(matches!(&e, Error::UnknownKey { layer: Source::Cr, key, .. } if key == "Mek-Trsut"));
        assert!(e.to_string().contains("known: Mek-Trust"), "{e}");
    }

    #[test]
    fn a_trailer_rejects_malformed_values() {
        let e = Layer::from_commit_message("S\n\nMek-Trust: sometimes\n").expect_err("an error");
        assert_eq!(e.to_string(), "CR: `trust` can't be `sometimes` (allowed: local, remote)");
        let e = Layer::from_commit_message("S\n\nMek-Trust:\n").expect_err("an error");
        assert!(matches!(e, Error::BadValue { .. }), "{e}");
        let e = Layer::from_commit_message("S\n\nMek-Trust: local\nMek-Trust: remote\n").expect_err("an error");
        assert_eq!(e, Error::Duplicate { layer: Source::Cr, key: "trust" });
    }

    #[test]
    fn trailers_are_read_the_way_git_reads_them() {
        // Case of the name and of line endings don't matter; spaces around the value neither.
        assert_eq!(cr("S\r\n\r\nmek-trust:   local \r\n").get(Key::Trust).expect("a value").as_str(), "local");
        // Only the last paragraph counts, and not the subject's.
        assert_eq!(cr("S\n\nMek-Trust: local\n\nbody\n").get(Key::Trust), None);
        assert_eq!(cr("Mek-Trust: local\n").get(Key::Trust), None);
        assert_eq!(cr("").get(Key::Trust), None);
    }

    #[test]
    fn every_key_round_trips_through_each_layer() {
        for key in Key::ALL {
            for choice in key.choices() {
                let file = format!("[{TABLE}]\n{} = \"{choice}\"\n", key.name());
                let msg = format!("S\n\n{}: {choice}\n", key.trailer());
                assert_eq!(repo(&file).get(*key).expect("a value").as_str(), *choice);
                assert_eq!(cr(&msg).get(*key).expect("a value").as_str(), *choice);
            }
            assert!(Settings::builtin_server().get(*key).is_some(), "{key:?} has no default");
        }
    }
}

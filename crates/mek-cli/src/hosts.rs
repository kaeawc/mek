//! The tokens `mek auth login` got, one for each of mek's servers, in a file only this user can read and
//! write: `hosts.toml` in `$XDG_CONFIG_HOME/mek` (else `~/.config/mek`; on Windows `%APPDATA%\mek`).
//!
//! ```toml
//! ["https://mekkee.com"]
//! token = "..."
//! ```
//!
//! A token is filed under its server's URL, as [`mek_server`](crate::host::mek_server) writes it, and goes
//! to that server only. `MEK_TOKEN`, when it is set, wins over the file.

use crate::host::Surroundings;
use crate::private;
use crate::token::MekToken;
use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

/// Far more than a few servers' tokens.
const MAX_FILE: u64 = 1 << 16;

/// The file, wherever this user's is.
#[derive(Clone, Debug)]
pub struct Hosts {
    /// None if the surroundings don't say where this user's configuration is.
    file: Option<PathBuf>,
}

/// Why the file can't be read or written. It names the file, never a token.
#[derive(Debug, thiserror::Error)]
pub enum HostsError {
    #[error("no home directory is set, so there is nowhere to keep mek's token: set MEK_TOKEN instead")]
    Nowhere,
    #[error("{path}: {why}")]
    File { path: String, why: String },
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    token: String,
}

/// Where programs keep this user's configuration, on the system `os`.
fn config_dir(os: &str, around: &dyn Surroundings) -> Option<PathBuf> {
    // A relative path would be another file in each directory.
    let dir = |name: &str| around.var(name).map(PathBuf::from).filter(|path| path.is_absolute());
    let base = match os {
        "windows" => dir("APPDATA")?,
        _ => dir("XDG_CONFIG_HOME").or_else(|| Some(dir("HOME")?.join(".config")))?,
    };
    Some(base.join("mek"))
}

impl Hosts {
    /// This user's.
    pub fn of_user(around: &dyn Surroundings) -> Hosts {
        Hosts { file: config_dir(std::env::consts::OS, around).map(|dir| dir.join("hosts.toml")) }
    }

    /// The file at `path`.
    pub fn at(path: &Path) -> Hosts {
        Hosts { file: Some(path.to_owned()) }
    }

    /// Where the file is.
    pub fn path(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    /// The token for `server`, if one is kept. No file is no token.
    ///
    /// # Errors
    /// If the file can't be read or isn't one this program wrote.
    pub fn token(&self, server: &str) -> Result<Option<MekToken>, HostsError> {
        let Some(path) = self.file.as_deref() else { return Ok(None) };
        if !path.exists() {
            return Ok(None);
        }
        let mut tokens = read(path)?;
        Ok(tokens.remove(server).map(MekToken))
    }

    /// Keeps `token` for `server`, in place of the one it had.
    ///
    /// # Errors
    /// If the file can't be read or written.
    pub fn save(&self, server: &str, token: &MekToken) -> Result<(), HostsError> {
        let path = self.file.as_deref().ok_or(HostsError::Nowhere)?;
        let mut tokens = if path.exists() { read(path)? } else { BTreeMap::new() };
        tokens.insert(server.to_owned(), token.0.clone());
        write(path, &tokens)
    }

    /// Drops the token for `server`, and says whether there was one.
    ///
    /// # Errors
    /// If the file can't be read or written.
    pub fn forget(&self, server: &str) -> Result<bool, HostsError> {
        let Some(path) = self.file.as_deref() else { return Ok(false) };
        if !path.exists() {
            return Ok(false);
        }
        let mut tokens = read(path)?;
        if tokens.remove(server).is_none() {
            return Ok(false);
        }
        write(path, &tokens)?;
        Ok(true)
    }
}

fn broken(path: &Path, why: impl ToString) -> HostsError {
    HostsError::File { path: path.display().to_string(), why: why.to_string() }
}

fn read(path: &Path) -> Result<BTreeMap<String, String>, HostsError> {
    // Opened as the private file it must be: one that others could open is closed to them first.
    let file = private::open(path).map_err(|e| broken(path, e))?;
    let mut text = String::new();
    file.take(MAX_FILE + 1).read_to_string(&mut text).map_err(|e| broken(path, e))?;
    if text.len() as u64 > MAX_FILE {
        return Err(broken(path, "it is too large to be mek's"));
    }
    // toml's own messages quote the line, which may hold a token.
    let entries: BTreeMap<String, Entry> = toml::from_str(&text).map_err(|_| broken(path, "it isn't a file mek wrote"))?;
    Ok(entries.into_iter().map(|(server, entry)| (server, entry.token)).collect())
}

/// Writes the whole file anew beside it and moves it in place, so a reader never sees half of it.
fn write(path: &Path, tokens: &BTreeMap<String, String>) -> Result<(), HostsError> {
    let mut text = String::new();
    for (server, token) in tokens {
        text.push_str(&format!("[{}]\ntoken = {}\n\n", quote(server), quote(token)));
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("hosts.toml");
    let new = path.with_file_name(format!(".{name}.new-{}", std::process::id()));
    // One left by a run that was killed before its rename holds a token too.
    if let Some(folder) = path.parent().and_then(|f| std::fs::read_dir(f).ok()) {
        let left = format!(".{name}.new-");
        for entry in folder.flatten().filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with(&left))) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let done = (|| {
        let mut file = private::open(&new)?;
        file.set_len(0)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&new, path)
    })();
    if done.is_err() {
        // What is left of it holds a token.
        let _ = std::fs::remove_file(&new);
    }
    done.map_err(|e| broken(path, e))
}

/// A TOML basic string.
fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Around;
    use mek_testkit::Scratch;

    fn token(text: &str) -> MekToken {
        MekToken(text.to_owned())
    }

    fn kept(hosts: &Hosts, server: &str) -> Option<String> {
        hosts.token(server).expect("read").map(|t| t.0)
    }

    #[tokio::test]
    async fn a_token_is_kept_for_its_server_only_and_forgotten() {
        let scratch = Scratch::new("hosts");
        let hosts = Hosts::at(&scratch.path().join("mek/hosts.toml"));
        assert_eq!(kept(&hosts, "https://mekkee.com"), None, "no file is no token");
        std::fs::create_dir_all(scratch.path().join("mek")).expect("folder");
        std::fs::write(scratch.path().join("mek/.hosts.toml.new-1"), "left by a killed run").expect("leftover");
        hosts.save("https://mekkee.com", &token("one")).expect("save");
        hosts.save("http://127.0.0.1:8787", &token("two \"quoted\" \\ \u{7}")).expect("save");
        assert_eq!(kept(&hosts, "https://mekkee.com").as_deref(), Some("one"));
        assert_eq!(kept(&hosts, "http://127.0.0.1:8787").as_deref(), Some("two \"quoted\" \\ \u{7}"));
        assert_eq!(kept(&hosts, "https://mek.fly.dev"), None);
        hosts.save("https://mekkee.com", &token("three")).expect("save again");
        assert_eq!(kept(&hosts, "https://mekkee.com").as_deref(), Some("three"));
        assert!(hosts.forget("https://mekkee.com").expect("forget"));
        assert!(!hosts.forget("https://mekkee.com").expect("forget again"));
        assert_eq!(kept(&hosts, "https://mekkee.com"), None);
        assert_eq!(kept(&hosts, "http://127.0.0.1:8787").as_deref(), Some("two \"quoted\" \\ \u{7}"));
        let left: Vec<_> = std::fs::read_dir(scratch.path().join("mek")).expect("list").map(|e| e.expect("entry").file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from("hosts.toml")], "nothing is left beside it");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn only_this_user_can_read_the_file() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        let scratch = Scratch::new("hosts");
        let path = scratch.path().join("mek/hosts.toml");
        let hosts = Hosts::at(&path);
        hosts.save("https://mekkee.com", &token("one")).expect("save");
        let mode = |p: &Path| std::fs::metadata(p).expect("metadata").mode() & 0o7777;
        assert_eq!((mode(&scratch.path().join("mek")), mode(&path)), (0o700, 0o600));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        assert_eq!(kept(&hosts, "https://mekkee.com").as_deref(), Some("one"));
        assert_eq!(mode(&path), 0o600, "reading closes it to others again");
    }

    #[tokio::test]
    async fn a_file_mek_did_not_write_is_an_error_that_quotes_nothing_from_it() {
        let scratch = Scratch::new("hosts");
        let path = scratch.path().join("hosts.toml");
        std::fs::write(&path, "token = \"secret-value\" oops").expect("write");
        let error = Hosts::at(&path).token("https://mekkee.com").expect_err("broken").to_string();
        assert!(error.ends_with("it isn't a file mek wrote"), "{error}");
        assert!(!error.contains("secret-value"), "{error}");
    }

    #[test]
    fn the_file_is_in_this_users_configuration() {
        let at = |os: &str, around: Around| config_dir(os, &around).map(|dir| dir.join("hosts.toml"));
        let home = Around::default().var("HOME", "/home/me");
        assert_eq!(at("linux", home.clone()), Some(PathBuf::from("/home/me/.config/mek/hosts.toml")));
        assert_eq!(at("macos", home.clone()), Some(PathBuf::from("/home/me/.config/mek/hosts.toml")));
        assert_eq!(at("linux", home.var("XDG_CONFIG_HOME", "/cfg")), Some(PathBuf::from("/cfg/mek/hosts.toml")));
        assert_eq!(at("linux", Around::default().var("HOME", "relative")), None);
        assert!(at("windows", Around::default().var("APPDATA", "/c/Users/me/AppData/Roaming")).is_some());
        assert_eq!(at("windows", Around::default().var("HOME", "/home/me")), None);
    }
}

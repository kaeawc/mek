//! grotz, Bazel's remote cache, over Fly's private network (#59).
//!
//! A Bazel job's command has no network, so it reaches grotz through `mek job`: a unix socket in the
//! job's home ([`SOCKET`]) that `mek job` serves outside the job's network namespace and forwards to
//! `<app>.flycast:8081`, adding grotz's key and the client's name. The job never sees the key, and a
//! pull request's job can't write an action result: the proxy refuses `UpdateActionResult` unless the
//! spec allows it ([`RemoteCache::action_results`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The proxy's socket, relative to the job's home.
pub const SOCKET: &str = ".mek-cache.sock";

/// grotz's port on Fly's private network (tinkworks/grotz#6).
pub const PORT: u16 = 8081;

/// The variables [`Grotz::from_env`] reads, both needed.
pub const ENV: [&str; 2] = ["GROTZ_APP", "GROTZ_KEY"];

/// What `mek job` forwards the job's remote cache to.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteCache {
    /// `host:port`, plain HTTP/2 (gRPC without TLS: Fly's private network is `WireGuard` already).
    pub upstream: String,
    /// Headers added to every call, replacing any the job sent by the same name.
    pub headers: BTreeMap<String, String>,
    /// Whether the job may write action results (`UpdateActionResult`).
    #[serde(default)]
    pub action_results: bool,
}

impl std::fmt::Debug for RemoteCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteCache")
            .field("upstream", &self.upstream)
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .field("action_results", &self.action_results)
            .finish()
    }
}

/// grotz's app on Fly and its key: mek's secrets.
#[derive(Clone, PartialEq, Eq)]
pub struct Grotz {
    app: String,
    key: String,
}

impl std::fmt::Debug for Grotz {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // grotz keeps its app's name to itself: whoever knows it can wake the machine.
        f.debug_struct("Grotz").finish_non_exhaustive()
    }
}

impl Grotz {
    /// grotz from `GROTZ_APP` and `GROTZ_KEY`. `Err` names the first missing or malformed variable, for the
    /// boot log; then Bazel jobs build without a remote cache.
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Result<Grotz, &'static str> {
        let app = get("GROTZ_APP").filter(|a| !a.is_empty()).ok_or("GROTZ_APP")?;
        if !app.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            return Err("GROTZ_APP");
        }
        let key = get("GROTZ_KEY").filter(|k| !k.is_empty()).ok_or("GROTZ_KEY")?;
        if !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("GROTZ_KEY");
        }
        Ok(Grotz { app, key })
    }

    /// The job's remote cache for `repository` (`owner/name`): grotz over flycast, which wakes it.
    pub fn remote_cache(&self, repository: &str, action_results: bool) -> RemoteCache {
        let headers =
            BTreeMap::from([("x-grotz-client".to_owned(), format!("{repository}/mek")), ("x-grotz-key".to_owned(), self.key.clone())]);
        RemoteCache { upstream: format!("{}.flycast:{PORT}", self.app), headers, action_results }
    }
}

/// Bazel's flags for the proxy: the cache through [`SOCKET`], and local results uploaded only where the
/// proxy would take them.
pub fn bazel_flags(remote: &RemoteCache) -> Vec<String> {
    vec![
        "--remote_cache=grpc://mek-cache".to_owned(),
        format!("--remote_proxy=unix:{}{SOCKET}", crate::fetch::HOME),
        format!("--remote_upload_local_results={}", remote.action_results),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: BTreeMap<String, String> = pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn grotz_needs_both_variables_and_never_shows_its_key() {
        assert_eq!(Grotz::from_env(env(&[])), Err("GROTZ_APP"));
        assert_eq!(Grotz::from_env(env(&[("GROTZ_APP", "grotz")])), Err("GROTZ_KEY"));
        assert_eq!(Grotz::from_env(env(&[("GROTZ_APP", "grotz.evil:1"), ("GROTZ_KEY", "k")])), Err("GROTZ_APP"));
        assert_eq!(Grotz::from_env(env(&[("GROTZ_APP", "grotz"), ("GROTZ_KEY", "a b")])), Err("GROTZ_KEY"));
        let grotz = Grotz::from_env(env(&[("GROTZ_APP", "grotz"), ("GROTZ_KEY", "sekrit")])).expect("set");
        assert!(!format!("{grotz:?}").contains("sekrit"));
        let named = Grotz::from_env(env(&[("GROTZ_APP", "grotz-e8cd"), ("GROTZ_KEY", "k")])).expect("set");
        assert!(!format!("{named:?}").contains("e8cd"), "nor its app's name: whoever knows it can wake grotz");
        let remote = grotz.remote_cache("acme/app", false);
        assert_eq!(remote.upstream, "grotz.flycast:8081");
        assert_eq!(remote.headers.get("x-grotz-client").map(String::as_str), Some("acme/app/mek"));
        assert_eq!(remote.headers.get("x-grotz-key").map(String::as_str), Some("sekrit"));
        assert!(!format!("{remote:?}").contains("sekrit"));
    }

    #[test]
    fn bazel_reads_through_the_socket_and_uploads_only_where_allowed() {
        let grotz = Grotz { app: "grotz".to_owned(), key: "k".to_owned() };
        assert_eq!(
            bazel_flags(&grotz.remote_cache("a/b", false)),
            ["--remote_cache=grpc://mek-cache", "--remote_proxy=unix:~/.mek-cache.sock", "--remote_upload_local_results=false"]
        );
        assert!(bazel_flags(&grotz.remote_cache("a/b", true)).contains(&"--remote_upload_local_results=true".to_owned()));
    }
}

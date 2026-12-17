//! `mek settings`: read and change the settings mek's server stores for a tenant or a repository, and
//! read who changed them (docs/settings.md). Shaped like `gh config` and `gh variable`: `list`, `get`,
//! `set`, `delete`, with `-R OWNER/NAME` for a repository and `--owner OWNER` for a tenant. The token
//! is `MEK_TOKEN`, never an argument.
#![deny(clippy::arithmetic_side_effects)]

use anyhow::{Context as _, bail};
use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{HeaderName, HeaderValue, Method};
use mek_client::{ClientOptions, HttpClient};
use serde_json::{Value, json};

#[derive(clap::Subcommand)]
pub(crate) enum Command {
    /// Every setting, its value and where it came from.
    List(Where),
    /// One setting's value.
    Get(KeyArgs),
    /// Store a setting's value for the tenant or the repository.
    Set(SetArgs),
    /// Remove a stored value, so the layer below decides.
    Delete(KeyArgs),
    /// Who changed what, newest first.
    Log(LogArgs),
}

#[derive(clap::Args)]
pub(crate) struct Where {
    /// The repository, as OWNER/NAME.
    #[arg(short = 'R', long, conflicts_with = "owner", required_unless_present = "owner")]
    repo: Option<String>,
    /// The tenant: a GitHub owner, for all of its repositories.
    #[arg(long)]
    owner: Option<String>,
    /// mek's server. Default: `MEK_URL`, else <https://mek.fly.dev>. `https://` unless the host is loopback.
    #[arg(long, env = "MEK_URL")]
    server: Option<String>,
    /// Print the server's JSON.
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args)]
pub(crate) struct KeyArgs {
    /// The setting, such as `trust`.
    key: String,
    #[command(flatten)]
    at: Where,
}

#[derive(clap::Args)]
pub(crate) struct SetArgs {
    /// The setting, such as `trust`.
    key: String,
    /// Its value, one of its choices.
    value: String,
    #[command(flatten)]
    at: Where,
}

#[derive(clap::Args)]
pub(crate) struct LogArgs {
    /// How many entries, 1 to 100.
    #[arg(short = 'L', long, default_value_t = 30)]
    limit: u16,
    #[command(flatten)]
    at: Where,
}

pub(crate) async fn run(c: Command) -> anyhow::Result<()> {
    match c {
        Command::List(at) => {
            let answer = call(&at, Method::GET, "", None).await?;
            print(&at, &answer, list)
        }
        Command::Get(a) => {
            let answer = call(&a.at, Method::GET, &format!("/{}", segment(&a.key)?), None).await?;
            print(&a.at, &answer, |v| format!("{}\n", text(&v["value"])))
        }
        Command::Set(a) => {
            let body = json!({ "value": a.value }).to_string();
            let answer = call(&a.at, Method::PUT, &format!("/{}", segment(&a.key)?), Some(body)).await?;
            print(&a.at, &answer, changed)
        }
        Command::Delete(a) => {
            let answer = call(&a.at, Method::DELETE, &format!("/{}", segment(&a.key)?), None).await?;
            print(&a.at, &answer, changed)
        }
        Command::Log(a) => {
            let answer = call(&a.at, Method::GET, &format!("/log?limit={}", a.limit), None).await?;
            print(&a.at, &answer, log)
        }
    }
}

fn print(at: &Where, answer: &Value, human: impl Fn(&Value) -> String) -> anyhow::Result<()> {
    if at.json {
        println!("{}", serde_json::to_string_pretty(answer)?);
    } else {
        print!("{}", human(answer));
    }
    Ok(())
}

/// A path segment: a setting's name is lowercase letters, digits and `_`.
fn segment(key: &str) -> anyhow::Result<&str> {
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') {
        bail!("`{key}` isn't a setting's name");
    }
    Ok(key)
}

/// `/api/repos/OWNER/NAME/settings` or `/api/owners/OWNER/settings`, from the flags.
fn base(at: &Where) -> anyhow::Result<String> {
    let name = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
    match (&at.repo, &at.owner) {
        (Some(repo), None) => match repo.split_once('/') {
            Some((owner, repo)) if name(owner) && name(repo) => Ok(format!("/api/repos/{owner}/{repo}/settings")),
            _ => bail!("-R is OWNER/NAME, such as tinkworks/mek"),
        },
        (None, Some(owner)) if name(owner) => Ok(format!("/api/owners/{owner}/settings")),
        (None, Some(_)) => bail!("--owner is a GitHub owner, such as tinkworks"),
        _ => bail!("give -R OWNER/NAME or --owner OWNER"),
    }
}

async fn call(at: &Where, method: Method, rest: &str, body: Option<String>) -> anyhow::Result<Value> {
    let path = format!("{}{rest}", base(at)?);
    let server = mek_cli::daemon::server_url(at.server.as_deref().unwrap_or("https://mek.fly.dev"))?;
    let token = std::env::var("MEK_TOKEN")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .context("set MEK_TOKEN to your mek API token; it is never taken from the command line")?;
    let mut auth = HeaderValue::try_from(format!("Bearer {token}")).context("MEK_TOKEN isn't a header value")?;
    auth.set_sensitive(true);
    let mut headers: Vec<(HeaderName, HeaderValue)> = vec![(AUTHORIZATION, auth)];
    if body.is_some() {
        headers.push((CONTENT_TYPE, HeaderValue::from_static("application/json")));
    }
    let http = HttpClient::new(ClientOptions::default())?;
    let answer =
        http.send(method, &format!("{server}{path}"), &headers, body.map(Into::into)).await.with_context(|| format!("asking {server}"))?;
    let value: Value = serde_json::from_slice(&answer.body).unwrap_or(Value::Null);
    if !answer.status.is_success() {
        let why = value["error"]["message"].as_str().unwrap_or("no reason given");
        bail!("{} {}: {why}", answer.status.as_u16(), answer.status.canonical_reason().unwrap_or_default());
    }
    Ok(value)
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("-")
}

/// `KEY  VALUE  SOURCE` columns, then the warnings.
fn list(answer: &Value) -> String {
    let rows: Vec<[&str; 3]> =
        answer["settings"].as_array().into_iter().flatten().map(|s| [text(&s["key"]), text(&s["value"]), text(&s["source"])]).collect();
    let width = |i: usize| rows.iter().map(|r| r[i].len()).max().unwrap_or(0);
    let (key, value) = (width(0), width(1));
    let mut out = String::new();
    for [k, v, s] in &rows {
        out.push_str(&format!("{k:key$}  {v:value$}  {s}\n"));
    }
    for w in answer["warnings"].as_array().into_iter().flatten() {
        out.push_str(&format!("warning: {}\n", text(w)));
    }
    out
}

/// What a `set` or `delete` did.
fn changed(answer: &Value) -> String {
    let s = &answer["setting"];
    let now = format!("{} is {} (from {})", text(&s["key"]), text(&s["value"]), text(&s["source"]));
    match answer["entry"].as_object() {
        None => format!("unchanged: {now}\n"),
        Some(e) => {
            let was = e.get("old").and_then(Value::as_str).unwrap_or("unset");
            let stored = e.get("new").and_then(Value::as_str).unwrap_or("unset");
            let scope = e.get("scope").and_then(Value::as_str).unwrap_or("-");
            format!("{scope}: {} {was} -> {stored}; {now}\n", text(&s["key"]))
        }
    }
}

/// One line per entry: when, who, where, what.
fn log(answer: &Value) -> String {
    let mut out = String::new();
    for e in answer["entries"].as_array().into_iter().flatten() {
        let at = e["at_ms"].as_u64().map_or_else(|| "-".to_owned(), |ms| utc(ms.checked_div(1000).unwrap_or(0)));
        let old = e["old"].as_str().unwrap_or("unset");
        let new = e["new"].as_str().unwrap_or("unset");
        out.push_str(&format!("{at}  {}  {}  {} {old} -> {new}\n", text(&e["actor"]), text(&e["scope"]), text(&e["key"])));
    }
    out
}

/// `2026-12-17T14:05:09Z`, from seconds since the epoch (days to a civil date: Howard Hinnant's algorithm).
#[expect(clippy::arithmetic_side_effects, reason = "bounded: a u64 of seconds is at most 2^64 / 86400 days, far from overflow below")]
fn utc(unix: u64) -> String {
    let (days, day) = (unix / 86_400, unix % 86_400);
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + u64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", day / 3600, day / 60 % 60, day % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(repo: Option<&str>, owner: Option<&str>) -> Where {
        Where { repo: repo.map(str::to_owned), owner: owner.map(str::to_owned), server: None, json: false }
    }

    #[test]
    fn the_flags_name_one_scope() {
        assert_eq!(base(&at(Some("tinkworks/mek"), None)).expect("ok"), "/api/repos/tinkworks/mek/settings");
        assert_eq!(base(&at(None, Some("tinkworks"))).expect("ok"), "/api/owners/tinkworks/settings");
        for bad in [at(Some("mek"), None), at(Some("a/b/c"), None), at(Some("a/../b"), None), at(None, Some("a/b")), at(None, None)] {
            assert!(base(&bad).is_err());
        }
        assert!(segment("trust").is_ok());
        assert!(segment("../log").is_err());
        assert!(segment("").is_err());
    }

    #[test]
    fn times_are_utc() {
        assert_eq!(utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc(1_797_516_309), "2026-12-17T14:05:09Z");
        assert_eq!(utc(951_782_400), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn answers_read_as_lines() {
        let answer = json!({
            "settings": [{"key": "trust", "value": "local", "source": "tenant"}, {"key": "engine", "value": "x", "source": "server"}],
            "warnings": ["repository: stored `old` skipped"],
        });
        assert_eq!(list(&answer), "trust   local  tenant\nengine  x      server\nwarning: repository: stored `old` skipped\n");
        let set = json!({
            "setting": {"key": "trust", "value": "local", "source": "repository"},
            "entry": {"scope": "acme/w", "old": null, "new": "local"},
        });
        assert_eq!(changed(&set), "acme/w: trust unset -> local; trust is local (from repository)\n");
        let same = json!({"setting": {"key": "trust", "value": "local", "source": "repository"}, "entry": null});
        assert_eq!(changed(&same), "unchanged: trust is local (from repository)\n");
        let entries = json!({"entries": [{"at_ms": 1_797_516_309_000_u64, "actor": "user:alice", "scope": "acme", "key": "trust", "old": "remote", "new": null}]});
        assert_eq!(log(&entries), "2026-12-17T14:05:09Z  user:alice  acme  trust remote -> unset\n");
    }
}

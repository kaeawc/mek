//! `mek box run`: runs a command on the repository's box, a warm Fly machine of its own, over this working tree, and
//! prints its output as it comes (#277, #278, #279; docs/boxes.md).
//!
//! The working tree goes as the daemon sends it: the tracked files that differ from the newest commit the remote has,
//! scanned with erk first, then only the blobs mek lacks, then the manifest with the command. Untracked files and their
//! names stay here. The exit code is the command's.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use base64::Engine as _;
use http::{HeaderValue, Method, header};
use mek_client::{ClientOptions, HttpClient};
use serde_json::{Value, json};

#[derive(clap::Subcommand)]
pub(crate) enum Command {
    /// Run a command on the repository's box over this working tree, e.g. `mek box run -- cargo nextest run -p x`.
    Run(RunArgs),
}

#[derive(clap::Args)]
pub(crate) struct RunArgs {
    /// The worktree. Default: the current directory.
    #[arg(long, env = "MEK_WORKTREE")]
    worktree: Option<PathBuf>,
    /// mek's server. Default: `MEK_URL`, else <https://mek.fly.dev>.
    #[arg(long, env = "MEK_URL")]
    server: Option<String>,
    /// The repository, OWNER/NAME. Default: the git remote.
    #[arg(long)]
    repo: Option<String>,
    /// The commit the working tree is sent against: one the remote has. Default: the merge base of HEAD with its
    /// upstream branch, else with origin/HEAD.
    #[arg(long)]
    base: Option<String>,
    /// The machine: 8x (16 GB), 16x (32 GB), 16x-64gb or 16x-128gb.
    #[arg(long, default_value = "16x")]
    size: String,
    /// The longest the command may run, at most 1h.
    #[arg(long, value_parser = super::duration, default_value = "30m")]
    limit: Duration,
    /// Print where the time went when the run ends.
    #[arg(long)]
    trace: bool,
    /// The command and its arguments, after `--`.
    #[arg(required = true, last = true)]
    argv: Vec<String>,
}

pub(crate) async fn run(c: Command) -> anyhow::Result<ExitCode> {
    match c {
        Command::Run(a) => run_box(a).await,
    }
}

/// Scans the working tree against its base and sends its blobs, as the daemon does.
async fn send_tree(a: &RunArgs, began: Instant) -> anyhow::Result<Tree> {
    let worktree = match a.worktree.clone() {
        Some(w) => w,
        None => std::env::current_dir().context("a current directory")?,
    };
    let token = std::env::var("MEK_DAEMON_TOKEN")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow::anyhow!("set MEK_DAEMON_TOKEN to the daemon token; it is never taken from the command line"))?;
    let server = mek_cli::daemon::server_url(a.server.as_deref().unwrap_or("https://mek.fly.dev"))?;
    let repository = match a.repo.clone() {
        Some(repo) => repo,
        None => mek_cli::daemon::remote_repo(&worktree)?,
    };
    let base = match a.base.clone() {
        Some(base) => base,
        None => mek_cli::daemon::pushed_base(&worktree)?,
    };
    let scan = mek_cli::daemon::scan_against(&worktree, &base)?;
    let diffed = began.elapsed();
    let daemon = mek_cli::daemon::Daemon {
        transport: Arc::new(mek_cli::daemon::HttpTransport::new()?),
        server: server.clone(),
        token: token.clone(),
        repository: repository.clone(),
        worktree_id: mek_cli::daemon::worktree_id(&worktree)?,
        worktree,
        poll: Duration::ZERO,
        once: true,
        send_redacted: false,
        known: None,
        sleeper: Arc::new(mek_client::TokioSleeper),
    };
    let (manifest, _) = daemon.manifest(&scan, false);
    match daemon.findings(&scan) {
        Ok(findings) if findings.reports.is_empty() => {}
        Ok(findings) => {
            for report in &findings.reports {
                eprintln!("held: {report}");
            }
            anyhow::bail!("a changed file may hold a secret: nothing was sent. Redact it, or commit and push it, and run again");
        }
        Err(why) => anyhow::bail!("{why}; nothing was sent"),
    }
    let scanned = began.elapsed();
    daemon.send(&scan, &manifest).await.context("sending the working tree")?;
    let sent = began.elapsed();
    if !scan.skipped.is_empty() {
        eprintln!("mek box: {} changed files left out (over 4 MiB or unreadable)", scan.skipped.len());
    }
    let bytes: usize = scan.files.iter().filter_map(|f| f.content.as_ref().map(Vec::len)).sum();
    eprintln!(
        "mek box: {} files differ from {} ({} KB), {} untracked left here",
        scan.files.len(),
        &scan.base[..12.min(scan.base.len())],
        bytes / 1024,
        scan.untracked
    );
    Ok(Tree { server, token, manifest, diffed, scanned, uploaded: sent })
}

/// What was sent, and how long each step took from the command's start.
struct Tree {
    server: String,
    token: String,
    manifest: Value,
    diffed: Duration,
    scanned: Duration,
    uploaded: Duration,
}

async fn run_box(a: RunArgs) -> anyhow::Result<ExitCode> {
    let began = Instant::now();
    let Tree { server, token, manifest, diffed, scanned, uploaded } = send_tree(&a, began).await?;
    let http = HttpClient::new(ClientOptions { timeout: Duration::from_secs(30), max_body: Some(1 << 20), ..ClientOptions::default() })?;
    let mut auth = HeaderValue::from_str(&format!("Bearer {token}")).context("MEK_DAEMON_TOKEN isn't a header value")?;
    auth.set_sensitive(true);
    let body = json!({
        "manifest": manifest,
        "argv": a.argv,
        "size": a.size,
        "limit_secs": a.limit.as_secs(),
    });
    let headers = [(header::AUTHORIZATION, auth.clone()), (header::CONTENT_TYPE, HeaderValue::from_static("application/json"))];
    let r = http.send(Method::POST, &format!("{server}/api/v1/box/runs"), &headers, Some(serde_json::to_vec(&body)?.into())).await?;
    if !r.status.is_success() {
        anyhow::bail!("mek answered {} for the run: {}", r.status, String::from_utf8_lossy(&r.body));
    }
    let started: Value = r.json()?;
    let run = started.get("run").and_then(Value::as_str).context("mek's answer names no run")?.to_owned();
    let asked = began.elapsed();

    let mut from = 0usize;
    let mut first_byte = None;
    let mut out = std::io::stdout();
    loop {
        let url = format!("{server}/api/v1/box/runs/{run}/log?from={from}");
        let r = http.send(Method::GET, &url, &[(header::AUTHORIZATION, auth.clone())], None).await?;
        anyhow::ensure!(r.status.is_success(), "mek answered {} for the log: {}", r.status, String::from_utf8_lossy(&r.body));
        let piece: Value = r.json()?;
        let text = |k: &str| piece.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
        let data = base64::engine::general_purpose::STANDARD.decode(text("data").as_bytes()).context("the log's piece isn't base64")?;
        if !data.is_empty() {
            first_byte.get_or_insert_with(|| began.elapsed());
            out.write_all(&data)?;
            out.flush()?;
        }
        from = piece.get("next").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()).context("no next offset")?;
        if piece.get("done").and_then(Value::as_bool) == Some(true) {
            let ending = text("ending");
            eprintln!(
                "mek box: {ending} in {:.1} s, {} cents: {}",
                began.elapsed().as_secs_f64(),
                piece.get("cents").and_then(Value::as_u64).unwrap_or_default(),
                text("summary")
            );
            if a.trace {
                let ms = |d: Duration| d.as_millis();
                eprintln!(
                    "mek box: trace: diff {} ms, scan {} ms, upload {} ms, start asked {} ms, first output {} ms, end {} ms",
                    ms(diffed),
                    ms(scanned.saturating_sub(diffed)),
                    ms(uploaded.saturating_sub(scanned)),
                    ms(asked.saturating_sub(uploaded)),
                    first_byte.map_or_else(|| "-".to_owned(), |d| ms(d).to_string()),
                    ms(began.elapsed())
                );
                if let Some(timing) = piece.get("timing").filter(|t| !t.is_null()) {
                    eprintln!("mek box: trace: mek {timing}");
                }
            }
            let exit = piece.get("exit").and_then(Value::as_i64).and_then(|c| i32::try_from(c).ok());
            return Ok(match (ending.as_str(), exit) {
                ("passed", _) => ExitCode::SUCCESS,
                (_, Some(code)) => ExitCode::from(u8::try_from(code.clamp(1, 255)).unwrap_or(1)),
                _ => ExitCode::from(125),
            });
        }
    }
}

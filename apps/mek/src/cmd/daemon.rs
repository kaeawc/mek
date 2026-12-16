//! `mek daemon`: watch a worktree and send each tracked change to mek, hashes first, then only the
//! files the server lacks (slice 1 of #44/#45; docs/cli.md, "Before the push").

use anyhow::Context as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(clap::Args)]
pub(crate) struct Args {
    /// The worktree to watch. Default: the current directory.
    #[arg(long, env = "MEK_WORKTREE")]
    worktree: Option<PathBuf>,
    /// How often to scan for changes.
    #[arg(long, value_parser = super::duration, default_value = "250ms")]
    poll: Duration,
    /// Scan and send once, then exit.
    #[arg(long)]
    once: bool,
    /// mek's server. Default: `MEK_URL`, else <https://mek.fly.dev>. `https://` unless the host is loopback.
    #[arg(long, env = "MEK_URL")]
    server: Option<String>,
    /// The repository, OWNER/NAME. Default: the git remote (upstream, else origin, else the only one).
    #[arg(long)]
    repo: Option<String>,
}

pub(crate) async fn run(a: Args) -> anyhow::Result<()> {
    let worktree = a.worktree.unwrap_or_else(|| std::env::current_dir().expect("a current directory"));
    let token = std::env::var("MEK_DAEMON_TOKEN")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow::anyhow!("set MEK_DAEMON_TOKEN to the daemon token; it is never taken from the command line"))?;
    let server = mek_cli::daemon::server_url(a.server.as_deref().unwrap_or("https://mek.fly.dev"))?;
    let repository = match a.repo {
        Some(repo) => repo,
        None => mek_cli::daemon::remote_repo(&worktree)?,
    };
    let worktree_id = mek_cli::daemon::worktree_id(&worktree)?;

    let daemon = mek_cli::daemon::Daemon {
        transport: Arc::new(mek_cli::daemon::HttpTransport::new()?),
        server,
        token,
        repository,
        worktree,
        worktree_id,
        poll: a.poll,
        once: a.once,
        sleeper: Arc::new(mek_client::TokioSleeper),
    };
    daemon.run().await.context("the daemon stopped")
}

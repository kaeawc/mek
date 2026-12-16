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
    /// The working tree is already redacted (reviewed by you): send it, marking the manifest
    /// `redacted: true`. It refuses, sending nothing, while a scan still finds anything.
    #[arg(long)]
    send_redacted: bool,
    /// erk's known-secret store directory, shared with `erk known`: secrets enrolled there are matched
    /// too. Without it, no store is read and no file is created.
    #[arg(long)]
    erk_state_dir: Option<PathBuf>,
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
    // Only with the flag: opening the store creates its key file, and `mek daemon` leaves no files
    // behind unless asked.
    let known = match a.erk_state_dir {
        Some(dir) => Some(
            erk_store::Store::open(dir.join("known.json"), dir.join("key"))
                .with_context(|| format!("opening erk's known-secret store in {}", dir.display()))?,
        ),
        None => None,
    };

    let daemon = mek_cli::daemon::Daemon {
        transport: Arc::new(mek_cli::daemon::HttpTransport::new()?),
        server,
        token,
        repository,
        worktree,
        worktree_id,
        poll: a.poll,
        once: a.once,
        send_redacted: a.send_redacted,
        known,
        sleeper: Arc::new(mek_client::TokioSleeper),
    };
    let step = daemon.run().await.context("the daemon stopped")?;
    if step == mek_cli::daemon::Step::Held {
        anyhow::bail!("the change was held for review; nothing was sent");
    }
    Ok(())
}

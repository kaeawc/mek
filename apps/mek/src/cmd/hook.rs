//! `mek hook`: record an agent's edits for mek's provenance log (`mek_cli::hook`). Wire `pre` and
//! `post` as the harness's `PreToolUse` and `PostToolUse` hooks; `keygen` makes the key they sign with.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use mek_provenance::key::SigningKey;
use std::io::Read as _;
use std::path::{Path, PathBuf};

#[derive(clap::Subcommand)]
pub(crate) enum Command {
    /// Make a signing key, readable by you only, and print its public key.
    Keygen(KeyArgs),
    /// Before a tool call: keep the edited file's hash (reads the hook JSON on stdin).
    Pre,
    /// After a tool call: sign the edit record and send it to mek (reads the hook JSON on stdin).
    Post(PostArgs),
}

#[derive(clap::Args)]
pub(crate) struct KeyArgs {
    /// The key file. Default: `MEK_HOOK_KEY`, else `$XDG_CONFIG_HOME/mek/provenance.key` (or `~/.config`).
    #[arg(long, env = "MEK_HOOK_KEY")]
    key: Option<PathBuf>,
}

#[derive(clap::Args)]
pub(crate) struct PostArgs {
    #[command(flatten)]
    key: KeyArgs,
    /// mek's server. Default: `MEK_URL`, else <https://mek.fly.dev>. `https://` unless the host is loopback.
    #[arg(long, env = "MEK_URL")]
    server: Option<String>,
}

fn key_path(given: Option<PathBuf>) -> anyhow::Result<PathBuf> {
    if let Some(path) = given {
        return Ok(path);
    }
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".config")))
        .ok_or_else(|| anyhow::anyhow!("set MEK_HOOK_KEY, XDG_CONFIG_HOME or HOME"))?;
    Ok(config.join("mek").join("provenance.key"))
}

fn read_key(path: &Path) -> anyhow::Result<SigningKey> {
    if let Ok(Some(mode)) = mek_tls::keyfile::exposed(path) {
        anyhow::bail!("{} is readable by others (mode {mode:o}); chmod 600 it", path.display());
    }
    let text =
        std::fs::read_to_string(path).map_err(|e| anyhow::anyhow!("reading the key {}: {e} (run `mek hook keygen`)", path.display()))?;
    let pkcs8 = STANDARD.decode(text.trim()).map_err(|_| anyhow::anyhow!("{} isn't a base64 key", path.display()))?;
    SigningKey::from_pkcs8(&pkcs8).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))
}

pub(crate) async fn run(c: Command) -> anyhow::Result<()> {
    match c {
        Command::Keygen(a) => keygen(a),
        // A hook never blocks the agent: say what went wrong and let the tool call go on.
        Command::Pre => {
            if let Err(e) = pre() {
                eprintln!("mek hook pre: {e}");
            }
            Ok(())
        }
        Command::Post(a) => {
            if let Err(e) = post(a).await {
                eprintln!("mek hook post: {e}");
            }
            Ok(())
        }
    }
}

fn keygen(a: KeyArgs) -> anyhow::Result<()> {
    let path = key_path(a.key)?;
    if path.exists() {
        anyhow::bail!("{} exists; move it away first: its records would no longer verify as yours", path.display());
    }
    let (key, pkcs8) = SigningKey::generate()?;
    super::write_atomic(&path, STANDARD.encode(pkcs8).as_bytes())?;
    mek_tls::keyfile::restrict(&path)?;
    println!("{}", key.public());
    eprintln!("wrote {}; the line above is its public key", path.display());
    Ok(())
}

fn stdin() -> anyhow::Result<Option<mek_cli::hook::Input>> {
    let mut json = Vec::new();
    std::io::stdin().take(1 << 20).read_to_end(&mut json)?;
    Ok(mek_cli::hook::Input::parse(&json)?)
}

fn pre() -> anyhow::Result<()> {
    if let Some(input) = stdin()? {
        mek_cli::hook::pre(&input)?;
    }
    Ok(())
}

async fn post(a: PostArgs) -> anyhow::Result<()> {
    let Some(input) = stdin()? else { return Ok(()) };
    let Some(edit) = mek_cli::hook::record(&input)? else { return Ok(()) };
    let key = read_key(&key_path(a.key.key)?)?;
    let token = std::env::var("MEK_DAEMON_TOKEN")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow::anyhow!("set MEK_DAEMON_TOKEN; the record waits in the spool until then"))?;
    let server = mek_cli::daemon::server_url(a.server.as_deref().unwrap_or("https://mek.fly.dev"))?;
    let dir = mek_cli::hook::state_dir(&input.cwd)?;
    mek_cli::hook::send(&edit, &key, &dir, &server, &token).await?;
    Ok(())
}

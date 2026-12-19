//! `syntax-lint [--lint NAME].. [--ignore-suppressions] [--cache FILE] [PATH]..`
//!
//! Exit 0: nothing found. 1: a finding. 2: no Rust file under the paths.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use syntax_lint::tree::{Cache, check_files, rust_files};
use syntax_lint::{Config, Lint};

#[derive(Parser)]
#[command(version, about = "The clippy lints that need no type check, run on each Rust file's syntax")]
struct Args {
    /// Files or directories (default `.`). A directory named `target` or starting with `.` is not entered.
    paths: Vec<PathBuf>,
    /// Only these lints, by clippy's name (default: all).
    #[arg(long = "lint")]
    lints: Vec<String>,
    /// Report a site that `#[allow]` or `#[expect]` covers too, as clippy's `--force-warn` does.
    #[arg(long)]
    ignore_suppressions: bool,
    /// `too-many-arguments-threshold`: a function with more parameters is reported.
    #[arg(long, default_value_t = Config::default().too_many_arguments)]
    too_many_arguments: usize,
    /// `type-complexity-threshold`: a type scoring more is reported.
    #[arg(long, default_value_t = Config::default().type_complexity)]
    type_complexity: u64,
    /// Where the answers are kept by the hash of each file's bytes: a file seen again is not parsed again.
    #[arg(long)]
    cache: Option<PathBuf>,
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(code) => ExitCode::from(code),
        Err(message) => {
            eprintln!("syntax-lint: {message}");
            ExitCode::from(2)
        }
    }
}

fn run(args: Args) -> Result<u8, String> {
    let mut config = Config {
        ignore_suppressions: args.ignore_suppressions,
        too_many_arguments: args.too_many_arguments,
        type_complexity: args.type_complexity,
        ..Config::default()
    };
    if !args.lints.is_empty() {
        config.lints = args
            .lints
            .iter()
            .map(|name| Lint::from_name(name).ok_or_else(|| format!("no lint named `{name}`")))
            .collect::<Result<_, _>>()?;
    }
    let roots = if args.paths.is_empty() { vec![PathBuf::from(".")] } else { args.paths };
    let files = rust_files(&roots).map_err(|e| format!("listing the Rust files: {e}"))?;
    if files.is_empty() {
        println!("no Rust files under the given paths");
        return Ok(2);
    }
    let mut cache = args.cache.as_deref().map_or_else(Cache::default, Cache::load);
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let report = check_files(&files, &config, &mut cache, threads).map_err(|e| format!("reading the Rust files: {e}"))?;
    if let Some(file) = &args.cache
        && let Err(e) = cache.save(file)
    {
        // A cache is a shortcut: the answer stands without it.
        eprintln!("syntax-lint: not saving {}: {e}", file.display());
    }
    let mut total = 0_usize;
    for (path, found) in &report.findings {
        for f in found {
            println!("{}:{}:{}: error: {}", path.display(), f.line, f.column.saturating_add(1), f.lint);
            total = total.saturating_add(1);
        }
    }
    for (path, e) in &report.unparsed {
        println!("{}: not checked: {e}", path.display());
    }
    let cached = report.files.saturating_sub(report.parsed).saturating_sub(report.unparsed.len());
    println!(
        "{total} findings in {} files ({} parsed, {cached} from the cache, {} not checked)",
        report.files,
        report.parsed,
        report.unparsed.len()
    );
    Ok(u8::from(total > 0))
}

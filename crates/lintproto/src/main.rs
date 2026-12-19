//! `lintproto <root> [--cache FILE] [--threads N]`
//!
//! Lints every Rust file under `root` at the levels of its root `Cargo.toml` and prints what it
//! finds in clippy's shape, then one line of timings on stderr.

use lintproto::{Cache, Config, lint_tree};
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().unwrap_or_else(|| ".".into()));
    let (mut cache_file, mut threads) = (None, std::thread::available_parallelism().map_or(1, usize::from));
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--cache" => cache_file = args.next().map(PathBuf::from),
            "--threads" => threads = args.next().and_then(|n| n.parse().ok()).unwrap_or(threads),
            other => {
                eprintln!("unknown argument {other}");
                std::process::exit(2);
            }
        }
    }
    let config = Config::default();
    let started = Instant::now();
    let mut cache = cache_file.as_ref().and_then(|p| std::fs::read(p).ok()).map_or_default(|b| Cache::from_bytes(&b));
    let loaded = started.elapsed();
    let report = lint_tree(&root, &config, &mut cache, threads);
    let linted = started.elapsed();
    if let Some(Err(e)) = cache_file.as_ref().map(|path| std::fs::write(path, cache.to_bytes())) {
        eprintln!("cache not written: {e}");
    }
    for (path, f) in &report.findings {
        println!("{}: {}\n  --> {path}:{}:{}\n  = note: `{}`\n", f.level.word(), f.message, f.line, f.column, f.lint.name());
    }
    eprintln!(
        "files={} cache_hits={} findings={} threads={threads} cache_load_ms={} total_ms={}",
        report.files,
        report.hits,
        report.findings.len(),
        loaded.as_millis(),
        linted.as_millis()
    );
    let failed = report.findings.iter().any(|(_, f)| f.level >= lintproto::Level::Deny);
    std::process::exit(i32::from(failed));
}

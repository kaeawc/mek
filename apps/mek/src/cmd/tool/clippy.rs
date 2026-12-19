//! `mek tool clippy`: clippy over every target and feature set of a repository in one plan, on one target
//! directory, linting a crate once for every set where it can't tell the difference.
//!
//! For each set the tool reads cargo's unit graph (nothing is compiled), and keys each workspace crate by what
//! its lint depends on: the unit graph below it (every dependency's version, features and profile), the source of
//! it and of every path dependency, the toolchain's and clippy's version, and the files that configure them. A
//! crate is then linted in the first set that reaches its key and skipped in the later ones whose key is the same;
//! a key that passed before, in a stamp the machine kept, is not linted again. A crate's key holds the target, the
//! `--cfg` names and the environment only when the crate can tell them apart (`Source::sensitive`): its source
//! reads a cfg that names an operating system, a family or one of the set's own cfgs, it has a build script, an
//! environment macro of the set's environment, a target-specific table, or an API whose types change with the
//! platform. The sets run in order, each as one `cargo clippy --no-deps` over its crates, so they share one
//! target directory and every unit their graphs have in common is built once.
//!
//! Exit codes are `mek tool`'s: 0 passed, 1 a lint failed, 2 couldn't check.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::BufRead as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context as _, bail};
use serde_json::Value;

use super::process;

/// Part of every key: a change to how keys are made starts every stamp over.
const KEY_VERSION: &str = "mek-clippy-1";

/// The names a source file only has when its types change with the platform: C's `long` is 32 bits on Windows and
/// 64 on Linux, so a cast of one is useless on one and needed on the other.
const PLATFORM_API: &[&str] = &["libc::", "c_long", "c_ulong", "c_char", "std::os::", "winapi", "windows_sys", "core::arch", "std::arch"];

/// One target and feature set, as `commands.rs` writes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Set {
    pub name: String,
    pub target: Option<String>,
    /// `["cargo"]`, or `["cargo", "xwin"]` for the Windows target.
    pub program: Vec<String>,
    /// Cargo's build options: features, `--no-default-features`, `--profile`.
    pub args: Vec<String>,
    pub cfg: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// The directory of the workspace below the repository's root; empty for the root's.
    pub workspace: String,
    /// Lint every crate in this set, whether or not an earlier one gave it the same key.
    pub exhaustive: bool,
}

impl Set {
    pub(super) fn parse(text: &str) -> anyhow::Result<Set> {
        let v: Value = serde_json::from_str(text).with_context(|| format!("--set {text:.200} is not JSON"))?;
        let strings = |key: &str| -> Vec<String> {
            v.get(key).and_then(Value::as_array).map_or_else(Vec::new, |a| a.iter().filter_map(|s| s.as_str().map(str::to_owned)).collect())
        };
        let text_of = |key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
        let name = text_of("name").filter(|n| !n.is_empty()).context("a set has a `name`")?;
        let mut program = strings("program");
        if program.is_empty() {
            program.push("cargo".to_owned());
        }
        let env = v
            .get("env")
            .and_then(Value::as_object)
            .map_or_else(BTreeMap::new, |o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect());
        Ok(Set {
            name,
            target: text_of("target"),
            program,
            args: strings("args"),
            cfg: strings("cfg"),
            env,
            workspace: text_of("workspace").unwrap_or_default(),
            exhaustive: v.get("exhaustive").and_then(Value::as_bool).unwrap_or(false),
        })
    }

    /// What names the set in a diagnostic: its target and its build options.
    fn describe(&self) -> String {
        let args = if self.args.is_empty() { "default features".to_owned() } else { self.args.join(" ") };
        format!("{}, {args}", self.target.as_deref().unwrap_or("host target"))
    }

    /// The `--config` that adds the set's `--cfg` names to its target's rustflags.
    fn cfg_config(&self) -> Option<String> {
        if self.cfg.is_empty() {
            return None;
        }
        let flags: Vec<String> = self.cfg.iter().flat_map(|c| ["--cfg".to_owned(), c.clone()]).collect();
        let key = self.target.as_ref().map_or_else(|| "build.rustflags".to_owned(), |t| format!("target.{t}.rustflags"));
        Some(format!("{key}={}", Value::from(flags)))
    }

    /// `selection` is `--workspace` or `-p` and a name for each crate.
    fn cargo_args(&self, selection: &[String]) -> Vec<String> {
        let mut argv: Vec<String> = ["--locked", "--offline", "--all-targets"].iter().map(|s| (*s).to_owned()).collect();
        argv.extend(selection.iter().cloned());
        argv.extend(self.args.iter().cloned());
        if let Some(target) = &self.target {
            argv.extend(["--target".to_owned(), target.clone()]);
        }
        if let Some(config) = self.cfg_config() {
            argv.extend(["--config".to_owned(), config]);
        }
        argv
    }
}

/// The units of cargo's `--unit-graph`, as much of each as can change a lint.
struct Unit {
    pkg: String,
    target: String,
    mode: String,
    profile: String,
    features: Vec<String>,
    /// Built for the machine's own platform, not the set's target: build scripts and procedural macros.
    host: bool,
    deps: Vec<(String, usize)>,
}

struct Graph {
    units: Vec<Unit>,
    roots: Vec<usize>,
}

fn parse_graph(v: &Value) -> anyhow::Result<Graph> {
    let units = v.get("units").and_then(Value::as_array).context("a unit graph has `units`")?;
    let mut out = Vec::with_capacity(units.len());
    for unit in units {
        let text = |p: &str| unit.pointer(p).and_then(Value::as_str).unwrap_or_default().to_owned();
        let mut features: Vec<String> = unit
            .get("features")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |f| f.iter().filter_map(|f| f.as_str().map(str::to_owned)).collect());
        features.sort();
        let deps = unit.get("dependencies").and_then(Value::as_array).map_or_else(Vec::new, |d| {
            d.iter()
                .filter_map(|d| Some((d.get("extern_crate_name")?.as_str()?.to_owned(), usize::try_from(d.get("index")?.as_u64()?).ok()?)))
                .collect()
        });
        let target = unit.get("target").map_or_else(String::new, |t| {
            let part = |k: &str| t.get(k).map_or_else(String::new, Value::to_string);
            format!("{}|{}|{}|{}", part("kind"), part("crate_types"), part("name"), part("edition"))
        });
        out.push(Unit {
            pkg: text("/pkg_id"),
            target,
            mode: text("/mode"),
            // `split_debuginfo` defaults per target and changes no lint.
            profile: unit.get("profile").map_or_else(String::new, |p| {
                let mut p = p.clone();
                if let Some(fields) = p.as_object_mut() {
                    fields.remove("split_debuginfo");
                }
                p.to_string()
            }),
            features,
            host: unit.get("platform").is_none_or(Value::is_null),
            deps,
        });
    }
    let roots = v
        .get("roots")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |r| r.iter().filter_map(|i| usize::try_from(i.as_u64()?).ok()).collect());
    if out.iter().any(|u| u.deps.iter().any(|(_, i)| *i >= out.len())) || roots.iter().any(|i| *i >= out.len()) {
        bail!("a unit graph names a unit it doesn't have");
    }
    Ok(Graph { units: out, roots })
}

/// A package's name and, for a path package, its directory, from a unit graph's `pkg_id`
/// (`path+file:///dir#1.0.0`, or `path+file:///dir#name@1.0.0` when the directory isn't the name).
fn package(id: &str) -> (String, Option<PathBuf>) {
    let Some((location, rest)) = id.rsplit_once('#') else { return (id.to_owned(), None) };
    let named = rest.split_once('@').map(|(name, _)| name.to_owned());
    if let Some(dir) = location.strip_prefix("path+file://") {
        let dir = PathBuf::from(dir);
        let name = named.or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
        (name, Some(dir))
    } else {
        let name = named.or_else(|| location.rsplit('/').next().map(str::to_owned)).unwrap_or_default();
        (name, None)
    }
}

/// What reading a path package's directory says.
#[derive(Clone, Default)]
struct Source {
    digest: [u8; 32],
    /// Every name inside a `cfg(...)`, `cfg_attr(...)` or `cfg!(...)`.
    cfg_names: BTreeSet<String>,
    /// The variables an `env!` or `option_env!` names.
    env_names: BTreeSet<String>,
    build_script: bool,
    target_tables: bool,
    platform_api: bool,
}

impl Source {
    /// Whether the package's lint can differ between the base target and `set`'s: see the module's comment.
    fn sensitive(&self, set: &Set) -> bool {
        self.build_script
            || self.target_tables
            || self.platform_api
            || self.cfg_names.iter().any(|n| n == "unix" || n == "windows" || n.starts_with("target_") || set.cfg.contains(n))
            || self.env_names.iter().any(|n| set.env.contains_key(n))
    }
}

/// The names inside every `cfg(`, `cfg_attr(` and `cfg!(` of `text`, strings left out.
fn scan_cfg(text: &str, names: &mut BTreeSet<String>) {
    let bytes = text.as_bytes();
    let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut at = 0;
    while let Some(found) = text.get(at..).and_then(|rest| rest.find("cfg")) {
        let start = at + found;
        at = start + 3;
        if start > 0 && bytes.get(start - 1).is_some_and(|b| ident(*b)) {
            continue;
        }
        let mut i = at;
        if text.get(i..).is_some_and(|r| r.starts_with("_attr")) {
            i += 5;
        }
        if bytes.get(i) == Some(&b'!') {
            i += 1;
        }
        if bytes.get(i) != Some(&b'(') {
            continue;
        }
        // The predicate: up to the matching parenthesis, at most 4 KB.
        let (mut depth, mut quoted, mut word) = (0usize, false, String::new());
        for (n, b) in bytes.iter().enumerate().skip(i).take(4096) {
            if quoted {
                quoted = *b != b'"';
                continue;
            }
            if ident(*b) {
                word.push(char::from(*b));
                continue;
            }
            if !word.is_empty() {
                names.insert(std::mem::take(&mut word));
            }
            match b {
                b'"' => quoted = true,
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        at = n + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        if !word.is_empty() {
            names.insert(word);
        }
    }
}

/// The variables named by `env!("NAME")` and `option_env!("NAME")` in `text`.
fn scan_env(text: &str, names: &mut BTreeSet<String>) {
    for marker in ["env!(\"", "env!( \""] {
        for part in text.split(marker).skip(1) {
            if let Some((name, _)) = part.split_once('"') {
                names.insert(name.to_owned());
            }
        }
    }
}

/// Reads path packages' directories once each.
struct Sources {
    /// Every path package's directory in the graphs: a directory below one that is another's is not part of it.
    packages: BTreeSet<PathBuf>,
    read: HashMap<PathBuf, Source>,
}

impl Sources {
    fn new(packages: BTreeSet<PathBuf>) -> Sources {
        Sources { packages, read: HashMap::new() }
    }

    fn get(&mut self, dir: &Path) -> anyhow::Result<Source> {
        if let Some(read) = self.read.get(dir) {
            return Ok(read.clone());
        }
        let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
        let mut source = Source::default();
        self.walk(dir, dir, &mut ctx, &mut source).with_context(|| format!("reading {}", dir.display()))?;
        source.digest.copy_from_slice(ctx.finish().as_ref());
        self.read.insert(dir.to_path_buf(), source.clone());
        Ok(source)
    }

    fn walk(&self, root: &Path, dir: &Path, ctx: &mut ring::digest::Context, source: &mut Source) -> anyhow::Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let kind = entry.file_type()?;
            let relative = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().into_owned();
            if kind.is_dir() {
                if name != "target" && name != ".git" && !self.packages.contains(&path) {
                    self.walk(root, &path, ctx, source)?;
                }
                continue;
            }
            ctx.update(relative.as_bytes());
            if kind.is_symlink() {
                ctx.update(b"\x01");
                ctx.update(std::fs::read_link(&path)?.to_string_lossy().as_bytes());
                continue;
            }
            let bytes = std::fs::read(&path)?;
            ctx.update(&u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_le_bytes());
            ctx.update(&bytes);
            let rust = path.extension().is_some_and(|e| e == "rs");
            if rust || name == "Cargo.toml" {
                let text = String::from_utf8_lossy(&bytes);
                if rust {
                    scan_cfg(&text, &mut source.cfg_names);
                    scan_env(&text, &mut source.env_names);
                    source.platform_api |= PLATFORM_API.iter().any(|api| text.contains(api));
                    if name == "build.rs" && path.parent() == Some(root) {
                        source.build_script = true;
                    }
                } else {
                    source.target_tables |= text.contains("[target.") || text.contains("[target ") || text.contains("\ntarget.");
                    source.build_script |=
                        text.lines().any(|l| l.trim_start().starts_with("build") && l.contains('=') && path.parent() == Some(root));
                }
            }
        }
        Ok(())
    }
}

/// The files that configure cargo, rustc and clippy for a workspace, from its directory up to the repository's
/// root (the one with `.git`), by name and bytes.
fn config_digest(workspace: &Path) -> anyhow::Result<[u8; 32]> {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut dir = Some(workspace);
    while let Some(d) = dir {
        for name in
            ["Cargo.toml", "clippy.toml", ".clippy.toml", "rust-toolchain.toml", "rust-toolchain", ".cargo/config.toml", ".cargo/config"]
        {
            ctx.update(name.as_bytes());
            match std::fs::read(d.join(name)) {
                Ok(bytes) => {
                    ctx.update(&u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_le_bytes());
                    ctx.update(&bytes);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => ctx.update(b"\x02"),
                Err(e) => return Err(anyhow::Error::new(e).context(format!("reading {name}"))),
            }
        }
        if d.join(".git").exists() {
            break;
        }
        dir = d.parent();
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(ctx.finish().as_ref());
    Ok(out)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn feed(ctx: &mut ring::digest::Context, text: &str) {
    ctx.update(&u64::try_from(text.len()).unwrap_or(u64::MAX).to_le_bytes());
    ctx.update(text.as_bytes());
}

/// What `crate_keys` knows about one set's crate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Key {
    pub key: String,
    /// Whether the key holds the target, the cfgs and the environment.
    pub sensitive: bool,
}

/// Each workspace crate's key in `set`, by name: the crates are the packages of the graph's root units.
fn crate_keys(graph: &Graph, set: &Set, sources: &mut Sources, base: &[u8; 32]) -> anyhow::Result<BTreeMap<String, Key>> {
    struct Walk<'a> {
        graph: &'a Graph,
        set: &'a Set,
        hashes: Vec<Option<([u8; 32], bool)>>,
    }
    impl Walk<'_> {
        fn unit(&mut self, i: usize, sources: &mut Sources) -> anyhow::Result<([u8; 32], bool)> {
            if let Some(Some(done)) = self.hashes.get(i) {
                return Ok(*done);
            }
            let graph = self.graph;
            let u = graph.units.get(i).context("a unit graph names a unit it doesn't have")?;
            let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
            let (name, dir) = package(&u.pkg);
            let mut sensitive = u.mode == "run-custom-build" && dir.is_some();
            match dir {
                Some(dir) => {
                    let source = sources.get(&dir)?;
                    feed(&mut ctx, &format!("path {name}"));
                    ctx.update(&source.digest);
                    sensitive |= source.sensitive(self.set);
                }
                None => feed(&mut ctx, &u.pkg),
            }
            for part in [&u.target, &u.mode, &u.profile, &u.features.join(",")] {
                feed(&mut ctx, part);
            }
            // Built for the target or for the machine: not which target.
            feed(&mut ctx, if u.host { "host" } else { "target" });
            let mut deps = Vec::new();
            for (extern_name, index) in &u.deps {
                let (hash, dep_sensitive) = self.unit(*index, sources)?;
                sensitive |= dep_sensitive;
                deps.push((extern_name.clone(), hash));
            }
            deps.sort();
            for (extern_name, hash) in deps {
                feed(&mut ctx, &extern_name);
                ctx.update(&hash);
            }
            let mut out = [0u8; 32];
            out.copy_from_slice(ctx.finish().as_ref());
            if let Some(slot) = self.hashes.get_mut(i) {
                *slot = Some((out, sensitive));
            }
            Ok((out, sensitive))
        }
    }
    let mut walk = Walk { graph, set, hashes: vec![None; graph.units.len()] };
    let mut roots: BTreeMap<String, Vec<([u8; 32], bool)>> = BTreeMap::new();
    for root in &graph.roots {
        let unit = graph.units.get(*root).context("a root unit")?;
        roots.entry(unit.pkg.clone()).or_default().push(walk.unit(*root, sources)?);
    }
    let mut keys = BTreeMap::new();
    for (pkg, mut units) in roots {
        units.sort_unstable();
        let sensitive = set.exhaustive || units.iter().any(|(_, s)| *s);
        let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
        feed(&mut ctx, KEY_VERSION);
        ctx.update(base);
        for (hash, _) in &units {
            ctx.update(hash);
        }
        if sensitive {
            feed(&mut ctx, set.target.as_deref().unwrap_or("host"));
            feed(&mut ctx, &set.cfg.join(","));
            for (k, v) in &set.env {
                feed(&mut ctx, k);
                feed(&mut ctx, v);
            }
        }
        let (name, _) = package(&pkg);
        keys.insert(name, Key { key: hex(ctx.finish().as_ref()), sensitive });
    }
    Ok(keys)
}

/// What one set does.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Plan {
    /// Crates to lint here, with their keys.
    pub lint: BTreeMap<String, String>,
    /// Crates a stamp says passed already.
    pub reused: Vec<String>,
    /// Crates that have the same key as one an earlier set lints (or reuses): crate and set.
    pub same: Vec<(String, String)>,
}

/// Assigns each wanted crate to the first set that reaches its key. `keys` holds each set's crates' keys, in the
/// sets' order; `wanted` is the crates to lint, or all; `passed` says whether a stamp holds a key.
pub(super) fn assign(
    sets: &[Set],
    keys: &[BTreeMap<String, Key>],
    wanted: Option<&BTreeSet<String>>,
    passed: &dyn Fn(&str) -> bool,
) -> Vec<Plan> {
    let mut first: HashMap<String, String> = HashMap::new();
    let mut plans = Vec::new();
    for (set, keys) in sets.iter().zip(keys) {
        let mut plan = Plan::default();
        for (name, key) in keys {
            if wanted.is_some_and(|w| !w.contains(name)) {
                continue;
            }
            if let Some(earlier) = first.get(&key.key).filter(|_| !set.exhaustive) {
                plan.same.push((name.clone(), earlier.clone()));
            } else {
                first.entry(key.key.clone()).or_insert_with(|| set.name.clone());
                if passed(&key.key) {
                    plan.reused.push(name.clone());
                } else {
                    plan.lint.insert(name.clone(), key.key.clone());
                }
            }
        }
        plans.push(plan);
    }
    plans
}

/// The stamp of a key: a file named by it.
fn stamped(dir: Option<&Path>, key: &str) -> bool {
    dir.is_some_and(|d| d.join(key).is_file())
}

fn selection(names: &[String], all: usize) -> Vec<String> {
    if names.len() == all { vec!["--workspace".to_owned()] } else { names.iter().flat_map(|n| ["-p".to_owned(), n.clone()]).collect() }
}

/// Cargo's unit graph for `set` over `names` (all of the workspace's crates when empty).
fn unit_graph(root: &Path, set: &Set, names: &[String]) -> anyhow::Result<Option<Graph>> {
    let select = if names.is_empty() { vec!["--workspace".to_owned()] } else { selection(names, usize::MAX) };
    let mut cmd = process(set.program.first().map_or("cargo", String::as_str));
    cmd.arg("check").args(set.cargo_args(&select)).args(["-Zunstable-options", "--unit-graph"]);
    // `--unit-graph` is unstable; RUSTC_BOOTSTRAP lets the pinned stable toolchain take it.
    cmd.env("RUSTC_BOOTSTRAP", "1").envs(&set.env).current_dir(root.join(&set.workspace)).stdin(Stdio::null());
    let out = cmd.output().context("running cargo")?;
    if !out.status.success() {
        println!("cargo couldn't say what `{}` lints: {}\n{}", set.name, out.status, String::from_utf8_lossy(&out.stderr));
        return Ok(None);
    }
    Ok(Some(parse_graph(&serde_json::from_slice(&out.stdout).context("cargo's unit graph")?)?))
}

/// The toolchain: rustc's and clippy's own words about themselves, as the workspace's `rust-toolchain.toml` pins.
fn toolchain(dir: &Path, set: &Set) -> anyhow::Result<Option<String>> {
    let mut said = String::new();
    for argv in [&["rustc", "-vV"][..], &["cargo", "clippy", "-V"][..]] {
        let Some((program, args)) = argv.split_first() else { continue };
        let out = process(program)
            .args(args)
            .envs(&set.env)
            .current_dir(dir)
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("running {program}"))?;
        if !out.status.success() {
            println!("`{}` failed: {}", argv.join(" "), String::from_utf8_lossy(&out.stderr));
            return Ok(None);
        }
        said.push_str(&String::from_utf8_lossy(&out.stdout));
    }
    Ok(Some(said))
}

/// Runs `cargo clippy` over `names` for `set`; what it said in diagnostics goes to stdout with the crate and the
/// set named. The exit code, and the crates that had an error.
fn lint(root: &Path, set: &Set, names: &[String], all: usize) -> anyhow::Result<(i32, BTreeSet<String>)> {
    let mut cmd = process(set.program.first().map_or("cargo", String::as_str));
    cmd.args(set.program.get(1..).unwrap_or_default()).arg("clippy").args(set.cargo_args(&selection(names, all)));
    cmd.args(["--keep-going", "--message-format=json", "--no-deps", "--", "-D", "warnings"]);
    cmd.envs(&set.env).current_dir(root.join(&set.workspace)).stdin(Stdio::null()).stdout(Stdio::piped());
    let mut child = cmd.spawn().context("running cargo clippy")?;
    let mut failed = BTreeSet::new();
    let describe = set.describe();
    for line in std::io::BufReader::new(child.stdout.take().context("cargo's output")?).lines() {
        let Ok(message) = serde_json::from_str::<Value>(&line?) else { continue };
        if message.get("reason").and_then(Value::as_str) != Some("compiler-message") {
            continue;
        }
        let name = package(message.get("package_id").and_then(Value::as_str).unwrap_or_default()).0;
        let level = message.pointer("/message/level").and_then(Value::as_str).unwrap_or_default();
        if let Some(rendered) = message.pointer("/message/rendered").and_then(Value::as_str) {
            println!("{}", rendered.trim_end());
            if matches!(level, "error" | "warning") {
                println!("   = mek: in crate `{name}`, set `{}` ({describe})\n", set.name);
            }
        }
        if level == "error" {
            failed.insert(name);
        }
    }
    let status = child.wait().context("waiting for cargo clippy")?;
    let code = status.code().unwrap_or(1);
    Ok((
        if code == 0 {
            0
        } else if failed.is_empty() {
            2
        } else {
            1
        },
        failed,
    ))
}

/// The packages a set's `--features` qualify (`package/feature`, `package?/feature`).
fn qualified(args: &[String]) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let list = match arg.as_str() {
            "--features" | "-F" => args.next().map(String::as_str),
            other => other.strip_prefix("--features="),
        };
        for feature in list.unwrap_or_default().split([',', ' ']) {
            if let Some((package, _)) = feature.split_once('/') {
                found.insert(package.trim_end_matches('?').to_owned());
            }
        }
    }
    found
}

/// The unit graph of each set over the crates its entry names (`Some` and empty: the workspace's), all at once:
/// resolving compiles nothing, and each reads only the registry. A set with no entry has none.
fn unit_graphs(root: &Path, sets: &[Set], over: &[Option<&[String]>]) -> Vec<anyhow::Result<Option<Graph>>> {
    std::thread::scope(|scope| {
        let running: Vec<_> = sets
            .iter()
            .zip(over)
            .map(|(set, names)| scope.spawn(move || names.map_or(Ok(None), |names| unit_graph(root, set, names))))
            .collect();
        running.into_iter().map(|t| t.join().unwrap_or_else(|_| Err(anyhow::anyhow!("a cargo thread panicked")))).collect()
    })
}

/// What each set's crates are keyed on, and the key's base: the toolchain and the configuration. `None` when a
/// toolchain can't be read.
fn keys_of(root: &Path, sets: &[Set], graphs: &[Graph], sources: &mut Sources) -> anyhow::Result<Option<Keyed>> {
    let mut toolchains: HashMap<String, String> = HashMap::new();
    let (mut keys, mut bases) = (Vec::new(), Vec::new());
    for (set, graph) in sets.iter().zip(graphs) {
        let dir = root.join(&set.workspace);
        let said = if let Some(said) = toolchains.get(&set.workspace) {
            said.clone()
        } else {
            let Some(said) = toolchain(&dir, set)? else { return Ok(None) };
            toolchains.insert(set.workspace.clone(), said.clone());
            said
        };
        let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
        feed(&mut ctx, &said);
        ctx.update(&config_digest(&dir.canonicalize().unwrap_or(dir))?);
        let mut base = [0u8; 32];
        base.copy_from_slice(ctx.finish().as_ref());
        keys.push(crate_keys(graph, set, sources, &base)?);
        bases.push(base);
    }
    Ok(Some((keys, bases)))
}

/// Each set's crates' keys, and each set's base.
type Keyed = (Vec<BTreeMap<String, Key>>, Vec<[u8; 32]>);

/// [`super::Command::Clippy`]: see the module's comment. `stamps` is the directory a warm machine keeps.
pub(super) fn clippy(root: &Path, sets: &[String], packages: &[String], stamps: Option<&Path>) -> anyhow::Result<i32> {
    let sets: Vec<Set> = sets.iter().map(|s| Set::parse(s)).collect::<anyhow::Result<_>>()?;
    if sets.is_empty() {
        bail!("clippy needs a --set");
    }
    let mut graphs = Vec::new();
    for graph in unit_graphs(root, &sets, &vec![Some(&[][..]); sets.len()]) {
        match graph? {
            Some(graph) => graphs.push(graph),
            None => return Ok(2),
        }
    }
    let dirs: BTreeSet<PathBuf> = graphs.iter().flat_map(|g| g.units.iter()).filter_map(|u| package(&u.pkg).1).collect();
    let mut sources = Sources::new(dirs);
    let Some((keys, bases)) = keys_of(root, &sets, &graphs, &mut sources)? else { return Ok(2) };
    let wanted: Option<BTreeSet<String>> = (!packages.is_empty()).then(|| packages.iter().cloned().collect());
    let plans = assign(&sets, &keys, wanted.as_ref(), &|key| stamped(stamps, key));
    // Cargo takes `package/feature` only for a package it is asked to build, so those are linted too.
    let selected: Vec<Vec<String>> = sets
        .iter()
        .zip(&plans)
        .zip(&keys)
        .map(|((set, plan), keys)| {
            let mut names: BTreeSet<String> = plan.lint.keys().cloned().collect();
            if !names.is_empty() {
                names.extend(qualified(&set.args).into_iter().filter(|name| keys.contains_key(name)));
            }
            names.into_iter().collect()
        })
        .collect();
    // Cargo resolves features for the crates it is asked about: fewer than the workspace's may get other features
    // than the whole did, and then a key made from the workspace's graph is not what was linted. So the graph of
    // each selection is read as well (again at once), and a crate is stamped only when both give it one key.
    let over: Vec<Option<&[String]>> = selected
        .iter()
        .zip(&keys)
        .map(|(names, keys)| (!names.is_empty() && names.len() != keys.len()).then_some(names.as_slice()))
        .collect();
    let narrow = unit_graphs(root, &sets, &over);
    let mut failed: Vec<String> = Vec::new();
    let mut code = 0;
    for (n, narrow) in narrow.into_iter().enumerate() {
        let (Some(set), Some(plan), Some(keys), Some(base), Some(names)) =
            (sets.get(n), plans.get(n), keys.get(n), bases.get(n), selected.get(n))
        else {
            continue;
        };
        println!("== clippy {}: {}", set.name, set.describe());
        println!(
            "   {} of {} crates to lint: {} passed before with these inputs, {} the same as another set's",
            plan.lint.len(),
            plan.lint.len().saturating_add(plan.reused.len()).saturating_add(plan.same.len()),
            plan.reused.len(),
            plan.same.len()
        );
        for (name, earlier) in &plan.same {
            println!("   {name}: same inputs as in set `{earlier}`");
        }
        if names.is_empty() {
            continue;
        }
        let linted = match narrow? {
            Some(graph) => crate_keys(&graph, set, &mut sources, base)?,
            None => keys.clone(),
        };
        let (set_code, bad) = lint(root, set, names, keys.len())?;
        if set_code == 0 {
            // Best effort: a stamp that can't be written only means the crate is linted again.
            let agreed: Vec<&String> =
                plan.lint.iter().filter(|(name, key)| linted.get(*name).is_some_and(|k| k.key == **key)).map(|(_, key)| key).collect();
            if let Some(dir) = stamps.filter(|_| !agreed.is_empty()) {
                let _ = std::fs::create_dir_all(dir);
                for key in agreed {
                    let _ = std::fs::write(dir.join(key), b"");
                }
            }
        } else {
            code = if code == 1 { 1 } else { set_code };
            failed.extend(bad.into_iter().map(|c| format!("{c} ({})", set.name)));
        }
    }
    if code != 0 {
        failed.sort();
        println!("clippy failed: {}", failed.join(", "));
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    //! The tests that name `with_cargo_` run cargo and clippy over fixture workspaces: Bazel skips them (`BUILD.bazel`).
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt as _;

    fn write(root: &Path, files: &[(&str, &str)]) {
        for (path, text) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("dirs");
            std::fs::write(path, text).expect("write");
        }
    }

    fn manifest(name: &str, extra: &str) -> String {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{extra}\n")
    }

    /// A workspace of `core` (a feature `codec`), `app` that uses it and `plain` that has nothing to do with them.
    fn workspace(root: &Path) {
        write(
            root,
            &[
                ("Cargo.toml", "[workspace]\nmembers = [\"core\", \"app\", \"plain\"]\nresolver = \"3\"\n"),
                ("core/Cargo.toml", &manifest("core", "[features]\ncodec = []\n")),
                ("core/src/lib.rs", "pub fn id(x: i32) -> i32 {\n    x\n}\n"),
                ("app/Cargo.toml", &manifest("app", "[dependencies]\ncore = { path = \"../core\", features = [] }\n")),
                ("app/src/lib.rs", "pub fn id(x: i32) -> i32 {\n    core::id(x)\n}\n"),
                ("plain/Cargo.toml", &manifest("plain", "")),
                ("plain/src/lib.rs", "pub fn one() -> i32 {\n    1\n}\n"),
            ],
        );
        lock(root);
    }

    fn lock(root: &Path) {
        let out = process("cargo").args(["generate-lockfile", "--offline"]).current_dir(root).output().expect("cargo");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// A `cargo` that only records each `clippy` it is asked for (one line each in `clippy.log`) and answers the
    /// rest, the unit graphs, as cargo does: a target this machine has no standard library for can be linted.
    fn recording_cargo(root: &Path) -> String {
        let path = root.join("recording-cargo");
        write(
            root,
            &[("recording-cargo", "#!/bin/sh\nif [ \"$1\" = clippy ]; then echo \"$*\" >> \"$LOG\"; exit 0; fi\nexec cargo \"$@\"\n")],
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        path.display().to_string()
    }

    fn set(root: &Path, extra: Value) -> String {
        let mut set = json!({"name": "linux", "env": {"CARGO_TARGET_DIR": root.join("target").display().to_string()}});
        for (k, v) in extra.as_object().expect("an object") {
            set[k] = v.clone();
        }
        set.to_string()
    }

    fn host() -> String {
        let out = process("rustc").arg("-vV").output().expect("rustc");
        String::from_utf8_lossy(&out.stdout).lines().find_map(|l| l.strip_prefix("host: ").map(str::to_owned)).expect("a host")
    }

    #[test]
    fn a_cfg_names_what_it_reads() {
        let mut names = BTreeSet::new();
        scan_cfg(
            "#[cfg(all(unix, not(feature = \"windows\")))]\nfn a() {}\n#[cfg_attr(target_os = \"linux\", derive(Debug))] struct S;\nif cfg!(simee_no_sdk) {}\nfn my_cfg(x: u8) {}",
            &mut names,
        );
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        assert!(names.contains(&"unix") && names.contains(&"target_os") && names.contains(&"simee_no_sdk"), "{names:?}");
        assert!(!names.contains(&"windows"), "a string is not a name: {names:?}");
        assert!(!names.contains(&"x"), "`my_cfg(` is not a cfg: {names:?}");
        let mut env = BTreeSet::new();
        scan_env("const A: &str = env!(\"CARGO_PKG_NAME\"); let b = option_env!(\"MY_VAR\");", &mut env);
        assert_eq!(env.iter().map(String::as_str).collect::<Vec<_>>(), ["CARGO_PKG_NAME", "MY_VAR"]);
    }

    #[test]
    fn features_name_the_packages_they_qualify() {
        let args: Vec<String> =
            ["--features", "simee/openh264,dep?/x plain", "--profile", "ci", "--features=b/y"].iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(qualified(&args).into_iter().collect::<Vec<_>>(), ["b", "dep", "simee"]);
    }

    #[test]
    fn a_package_id_names_its_directory_and_crate() {
        assert_eq!(package("path+file:///w/crates/sim-core#0.5.1"), ("sim-core".to_owned(), Some(PathBuf::from("/w/crates/sim-core"))));
        assert_eq!(
            package("path+file:///w/crates/sim-core#simee-core@0.5.1"),
            ("simee-core".to_owned(), Some(PathBuf::from("/w/crates/sim-core")))
        );
        assert_eq!(package("registry+https://github.com/rust-lang/crates.io-index#serde@1.0.1").0, "serde");
        assert_eq!(package("registry+https://github.com/rust-lang/crates.io-index#serde@1.0.1").1, None);
    }

    #[test]
    fn a_crate_is_assigned_to_the_first_set_with_its_inputs_unless_that_set_is_exhaustive() {
        let sets: Vec<Set> =
            ["a", "b", "c"].iter().map(|n| Set::parse(&json!({"name": n, "exhaustive": *n == "c"}).to_string()).expect("set")).collect();
        let key = |k: &str| Key { key: k.to_owned(), sensitive: false };
        let keys = vec![
            BTreeMap::from([("x".to_owned(), key("1")), ("y".to_owned(), key("2"))]),
            BTreeMap::from([("x".to_owned(), key("1")), ("y".to_owned(), key("3"))]),
            BTreeMap::from([("x".to_owned(), key("1"))]),
        ];
        let plans = assign(&sets, &keys, None, &|k| k == "2");
        assert_eq!(plans[0].lint.keys().collect::<Vec<_>>(), ["x"]);
        assert_eq!(plans[0].reused, ["y"]);
        assert_eq!(plans[1].lint.keys().collect::<Vec<_>>(), ["y"]);
        assert_eq!(plans[1].same, [("x".to_owned(), "a".to_owned())]);
        assert!(plans[2].lint.contains_key("x") && plans[2].same.is_empty(), "{:?}: an exhaustive set lints it again", plans[2]);
        let wanted = BTreeSet::from(["y".to_owned()]);
        let only = assign(&sets, &keys, Some(&wanted), &|_| false);
        assert!(only[0].lint.contains_key("y") && !only[0].lint.contains_key("x"));
    }

    /// The sets of an exhaustive one lint what another set would have given the same inputs.
    #[test]
    fn an_exhaustive_set_lints_every_crate() {
        let sets: Vec<Set> = [("a", false), ("b", true)]
            .iter()
            .map(|(n, e)| Set::parse(&json!({"name": n, "exhaustive": e}).to_string()).expect("set"))
            .collect();
        let keys = vec![BTreeMap::from([("x".to_owned(), Key { key: "1".to_owned(), sensitive: false })]); 2];
        let plans = assign(&sets, &keys, None, &|_| false);
        assert!(plans[0].lint.contains_key("x") && plans[1].lint.contains_key("x"));
    }

    #[test]
    fn with_cargo_a_crate_that_cant_tell_the_targets_apart_is_linted_once_and_one_that_can_is_linted_on_each() {
        let scratch = mek_testkit::Scratch::new("clippy-targets");
        let root = scratch.path();
        workspace(root);
        // `core` reads a cfg of the operating system; `app` depends on it; `plain` reads nothing.
        write(
            root,
            &[(
                "core/src/lib.rs",
                "#[cfg(unix)]\npub fn id(x: i32) -> i32 {\n    x\n}\n#[cfg(not(unix))]\npub fn id(x: i32) -> i32 {\n    x\n}\n",
            )],
        );
        let log = root.join("clippy.log");
        let program = recording_cargo(root);
        let on = |name: &str, target: &str| {
            set(
                root,
                json!({"name": name, "target": target, "program": [program], "env": {"LOG": log.display().to_string(), "CARGO_TARGET_DIR": root.join("target").display().to_string()}}),
            )
        };
        let sets = [on("linux", &host()), on("windows", "x86_64-pc-windows-msvc"), on("mac", "aarch64-apple-darwin")];
        assert_eq!(clippy(root, &sets, &[], None).expect("ran"), 0);
        let lines: Vec<String> = std::fs::read_to_string(&log).expect("log").lines().map(str::to_owned).collect();
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[0].contains("--workspace") && lines[0].contains(&format!("--target {}", host())), "{}", lines[0]);
        for line in &lines[1..] {
            assert!(
                line.contains("-p app") && line.contains("-p core") && !line.contains("plain"),
                "plain is the same on every target: {line}"
            );
            assert!(line.contains("--no-deps") && line.contains("--keep-going"), "{line}");
        }
        assert!(lines[1].contains("--target x86_64-pc-windows-msvc") && lines[2].contains("--target aarch64-apple-darwin"));
    }

    #[test]
    fn with_cargo_a_feature_set_lints_only_the_crates_the_features_reach() {
        let scratch = mek_testkit::Scratch::new("clippy-features");
        let root = scratch.path();
        workspace(root);
        let log = root.join("clippy.log");
        let program = recording_cargo(root);
        let on = |name: &str, args: Value| {
            set(
                root,
                json!({"name": name, "args": args, "program": [program], "env": {"LOG": log.display().to_string(), "CARGO_TARGET_DIR": root.join("target").display().to_string()}}),
            )
        };
        let sets = [on("default", json!([])), on("codec", json!(["--features", "core/codec"]))];
        assert_eq!(clippy(root, &sets, &[], None).expect("ran"), 0);
        let lines: Vec<String> = std::fs::read_to_string(&log).expect("log").lines().map(str::to_owned).collect();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[1].contains("-p app") && lines[1].contains("-p core") && !lines[1].contains("plain"),
            "plain has the same units in both: {}",
            lines[1]
        );
    }

    #[test]
    fn with_cargo_a_stamp_skips_a_crate_until_it_or_what_it_uses_changes() {
        let scratch = mek_testkit::Scratch::new("clippy-stamps");
        let root = scratch.path();
        workspace(root);
        let log = root.join("clippy.log");
        let stamps = root.join("stamps");
        let program = recording_cargo(root);
        let sets = [set(
            root,
            json!({"program": [program], "env": {"LOG": log.display().to_string(), "CARGO_TARGET_DIR": root.join("target").display().to_string()}}),
        )];
        let runs = || std::fs::read_to_string(&log).map_or_else(|_| Vec::new(), |t| t.lines().map(str::to_owned).collect::<Vec<_>>());
        assert_eq!(clippy(root, &sets, &[], Some(&stamps)).expect("ran"), 0);
        assert_eq!(runs().len(), 1);
        assert_eq!(clippy(root, &sets, &[], Some(&stamps)).expect("ran"), 0);
        assert_eq!(runs().len(), 1, "everything passed with these inputs: nothing to lint");
        // A change to `core` lints it and `app`, which uses it; `plain` stays.
        write(root, &[("core/src/lib.rs", "pub fn id(x: i32) -> i32 {\n    x + 0\n}\n")]);
        assert_eq!(clippy(root, &sets, &[], Some(&stamps)).expect("ran"), 0);
        let last = runs().pop().expect("a run");
        assert!(last.contains("-p core") && last.contains("-p app") && !last.contains("plain"), "{last}");
        // A change to `app` lints `app` alone.
        write(root, &[("app/src/lib.rs", "pub fn id(x: i32) -> i32 {\n    core::id(x) + 0\n}\n")]);
        assert_eq!(clippy(root, &sets, &[], Some(&stamps)).expect("ran"), 0);
        let last = runs().pop().expect("a run");
        assert!(last.contains("-p app") && !last.contains("-p core") && !last.contains("plain"), "{last}");
        // clippy's own configuration is an input of every crate.
        write(root, &[("clippy.toml", "msrv = \"1.80\"\n")]);
        assert_eq!(clippy(root, &sets, &[], Some(&stamps)).expect("ran"), 0);
        assert!(runs().pop().expect("a run").contains("--workspace"));
        // Without a stamp directory every run lints.
        let before = runs().len();
        assert_eq!(clippy(root, &sets, &[], None).expect("ran"), 0);
        assert_eq!(runs().len(), before + 1);
    }

    /// Cargo gives a crate's dependencies the features the crates it is asked about want: a selection narrower than the
    /// workspace can build them otherwise, and then the workspace's graph is not what was linted.
    #[test]
    fn with_cargo_a_crate_linted_with_other_features_than_the_workspace_has_is_not_stamped() {
        let scratch = mek_testkit::Scratch::new("clippy-narrow");
        let root = scratch.path();
        workspace(root);
        write(
            root,
            &[
                ("core/Cargo.toml", &manifest("core", "[features]\ncodec = []\nextra = []\n")),
                ("other/Cargo.toml", &manifest("other", "[dependencies]\ncore = { path = \"../core\", features = [\"extra\"] }\n")),
                ("other/src/lib.rs", "pub use core::id;\n"),
                ("Cargo.toml", "[workspace]\nmembers = [\"core\", \"app\", \"plain\", \"other\"]\nresolver = \"3\"\n"),
            ],
        );
        lock(root);
        let (log, stamps, program) = (root.join("clippy.log"), root.join("stamps"), recording_cargo(root));
        let sets = [set(
            root,
            json!({"program": [program], "env": {"LOG": log.display().to_string(), "CARGO_TARGET_DIR": root.join("target").display().to_string()}}),
        )];
        let only_app = ["app".to_owned()];
        for runs in 1..=2 {
            assert_eq!(clippy(root, &sets, &only_app, Some(&stamps)).expect("ran"), 0);
            assert_eq!(std::fs::read_to_string(&log).expect("log").lines().count(), runs, "linted again: its stamp isn't there");
        }
        assert!(!stamps.exists(), "no stamp for a key that isn't what was linted");
        // Asked about everything, the workspace's own graph is what is linted, and that is stamped.
        assert_eq!(clippy(root, &sets, &[], Some(&stamps)).expect("ran"), 0);
        assert_eq!(std::fs::read_dir(&stamps).expect("stamps").count(), 4);
    }

    #[test]
    fn with_cargo_only_the_named_crates_are_linted() {
        let scratch = mek_testkit::Scratch::new("clippy-packages");
        let root = scratch.path();
        workspace(root);
        let log = root.join("clippy.log");
        let program = recording_cargo(root);
        let sets = [set(
            root,
            json!({"program": [program], "env": {"LOG": log.display().to_string(), "CARGO_TARGET_DIR": root.join("target").display().to_string()}}),
        )];
        assert_eq!(clippy(root, &sets, &["plain".to_owned(), "elsewhere".to_owned()], None).expect("ran"), 0);
        let lines = std::fs::read_to_string(&log).expect("log");
        assert!(lines.contains("-p plain") && !lines.contains("-p core") && !lines.contains("elsewhere"), "{lines}");
        assert_eq!(clippy(root, &sets, &["elsewhere".to_owned()], None).expect("ran"), 0, "no crate here is reached");
        assert_eq!(std::fs::read_to_string(&log).expect("log").lines().count(), 1);
    }

    /// A lint that fails today fails here, in the set it fails in and in no other: one fixture for each way a set
    /// differs (its features, its cfgs, its target), linted by the real clippy. A target other than this machine's
    /// needs its standard library installed, which a test can't count on: the arguments for one are checked above.
    #[test]
    fn with_cargo_a_lint_that_fails_in_one_set_fails_there_and_names_it() {
        let bad = "pub fn one() -> i32 {\n    return 1;\n}\n";
        let host = host();
        for (gate, failing) in [
            ("feature = \"codec\"", json!({"args": ["--features", "core/codec"]})),
            ("simee_no_sdk", json!({"cfg": ["simee_no_sdk"]})),
            ("simee_on_target", json!({"target": host, "cfg": ["simee_on_target"]})),
        ] {
            let scratch = mek_testkit::Scratch::new("clippy-fails");
            let root = scratch.path();
            workspace(root);
            write(
                root,
                &[(
                    "core/Cargo.toml",
                    &manifest(
                        "core",
                        "[features]\ncodec = []\n[lints.rust]\nunexpected_cfgs = { level = \"warn\", check-cfg = ['cfg(simee_no_sdk)', 'cfg(simee_on_target)'] }",
                    ),
                )],
            );
            write(root, &[("core/src/lib.rs", &format!("pub fn id(x: i32) -> i32 {{\n    x\n}}\n#[cfg({gate})]\n{bad}"))]);
            let plain = set(root, json!({"name": "plain"}));
            let mut failing = failing;
            failing["name"] = json!("failing");
            let failing = set(root, failing);
            assert_eq!(clippy(root, std::slice::from_ref(&plain), &[], None).expect("ran"), 0, "{gate}: the default set");
            assert_eq!(clippy(root, std::slice::from_ref(&failing), &[], None).expect("ran"), 1, "{gate}: its own set");
            assert_eq!(clippy(root, &[plain, failing], &[], None).expect("ran"), 1, "{gate}: both");
        }
    }

    #[test]
    fn with_cargo_a_failed_set_leaves_no_stamp_and_a_later_run_still_fails() {
        let scratch = mek_testkit::Scratch::new("clippy-failed-stamp");
        let root = scratch.path();
        workspace(root);
        write(root, &[("plain/src/lib.rs", "pub fn one() -> i32 {\n    return 1;\n}\n")]);
        let stamps = root.join("stamps");
        let sets = [set(root, json!({}))];
        for _ in 0..2 {
            assert_eq!(clippy(root, &sets, &[], Some(&stamps)).expect("ran"), 1);
        }
        assert!(!stamps.exists(), "a failed set stamps nothing");
    }
}

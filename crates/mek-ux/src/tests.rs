use super::*;
use mek_cli::{OPERATIONS, Operation};
use std::collections::BTreeSet;

/// The app's surfaces, as `app/` loads them: one `#[rune::split]` loader each. Read at run time, not
/// with `include_str!`: Bazel gives a test the file as data, and a compile-time path out of the crate
/// isn't an input of its clippy action (docs/development.md, "Baked paths").
fn app_surfaces() -> String {
    let dir = std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    std::fs::read_to_string(std::path::Path::new(&dir).join("../../app/src/surfaces.rs")).expect("app/src/surfaces.rs")
}

fn operation(command: (&str, &str)) -> Option<&'static Operation> {
    OPERATIONS.iter().find(|o| o.command == command)
}

fn tools() -> BTreeSet<String> {
    mek_cli::mcp::listed(OPERATIONS).map(Operation::tool).collect()
}

/// What a person can do in the app, they can type, and an agent can call (owner, 2026-12-17).
#[test]
fn every_action_is_a_command_and_a_tool() {
    let tools = tools();
    for (what, command) in ACTIONS.iter().map(|a| (a.id, a.command)).chain(SURFACES.iter().map(|s| (s.chunk, s.reads))) {
        let operation = operation(command).unwrap_or_else(|| panic!("{what}: `mek {} {}` is no command", command.0, command.1));
        assert!(tools.contains(&operation.tool()), "{what}: `{}` is no MCP tool", operation.tool());
    }
}

/// And the other way: nothing is only a command.
#[test]
fn every_command_is_in_the_app() {
    let used: BTreeSet<_> = ACTIONS.iter().map(|a| a.command).chain(SURFACES.iter().map(|s| s.reads)).collect();
    let missing: Vec<String> = OPERATIONS.iter().filter(|o| !used.contains(&o.command)).map(Operation::tool).collect();
    assert!(missing.is_empty(), "no action in the app does {missing:?}");
}

/// Each surface is a chunk of its own from the start, so the first page loads only what it shows.
#[test]
fn every_surface_is_a_split_chunk() {
    let surfaces = app_surfaces();
    let split: Vec<&str> = surfaces.split("#[rune::split(\"").skip(1).filter_map(|rest| rest.split('"').next()).collect();
    let mut chunks: Vec<&str> = SURFACES.iter().map(|s| s.chunk).collect();
    let mut found = split.clone();
    chunks.sort_unstable();
    found.sort_unstable();
    assert_eq!(found, chunks, "app/src/surfaces.rs and SURFACES name different chunks");
    let unique: BTreeSet<_> = split.iter().collect();
    assert_eq!(unique.len(), split.len(), "a chunk is loaded twice");
}

#[test]
fn actions_are_well_formed() {
    let mut ids = BTreeSet::new();
    let mut keys = BTreeSet::new();
    let surfaces: BTreeSet<_> = SURFACES.iter().map(|s| s.chunk).collect();
    for a in ACTIONS {
        assert!(ids.insert(a.id), "{} twice", a.id);
        assert!(surfaces.contains(a.surface()), "{}: no surface {}", a.id, a.surface());
        assert!(!a.label.is_empty() && !a.label.ends_with('.'), "{}: a label is short, without a full stop", a.id);
        if let Some(key) = a.key {
            assert!(keys.insert((a.surface(), key)), "{}: `{key}` is taken on {}", a.id, a.surface());
        }
    }
    let mut routes = BTreeSet::new();
    for s in SURFACES {
        assert!(routes.insert(s.route), "{}: route {} twice", s.chunk, s.route);
        assert!(s.route.starts_with('/'));
        assert!(s.chunk.bytes().all(|b| b.is_ascii_lowercase()), "{}: a chunk is a file name", s.chunk);
    }
}

#[test]
fn an_action_names_its_command_and_tool() {
    let approve = ACTIONS.iter().find(|a| a.id == "review.approve").expect("approve");
    assert_eq!((approve.surface(), approve.cli().as_str(), approve.tool().as_str()), ("review", "mek review approve", "review_approve"));
}

/// Every tab at every scope shows a surface; every surface but search (the top bar's) and the
/// pipeline (opened from Checks) is a tab somewhere; no two tabs share a route; and a surface's
/// own route is one of its tabs' where it has tabs.
#[test]
fn every_tab_is_a_surface_and_every_surface_is_reachable() {
    let chunks: BTreeSet<_> = SURFACES.iter().map(|s| s.chunk).collect();
    let mut routes = BTreeSet::new();
    for t in TABS {
        assert!(chunks.contains(t.chunk), "{:?} {}: no surface {}", t.scope, t.title, t.chunk);
        assert!(routes.insert(t.route), "{} twice", t.route);
        assert!(t.route.starts_with('/'));
    }
    for s in SURFACES {
        let tabs: Vec<_> = TABS.iter().filter(|t| t.chunk == s.chunk).collect();
        if matches!(s.chunk, "search" | "pipeline") {
            assert!(tabs.is_empty(), "{} is no tab", s.chunk);
            continue;
        }
        assert!(!tabs.is_empty(), "{}: no tab reaches it", s.chunk);
        assert!(tabs.iter().any(|t| t.route == s.route), "{}: {} is none of its tabs' routes", s.chunk, s.route);
    }
    for scope in [Scope::You, Scope::Org, Scope::Dir, Scope::Repo, Scope::Change] {
        assert!(tabs(scope).count() >= 3, "{scope:?} has its tabs");
    }
}

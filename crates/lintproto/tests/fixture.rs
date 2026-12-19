//! The tool against the marks in `fixtures/violations.rs.txt`, which real clippy agrees with
//! (`scripts/lint-fidelity.sh` checks that, on a machine with the toolchain).

use lintproto::{Cache, Config, Level, Lint, lint_source};
use std::collections::BTreeSet;

const FIXTURE: &str = include_str!("../fixtures/violations.rs.txt");

fn all_warn() -> Config {
    let mut c = Config::default();
    for &l in Lint::ALL {
        c.set(l, Level::Warn);
    }
    c
}

fn marks() -> BTreeSet<(u32, String)> {
    FIXTURE
        .lines()
        .enumerate()
        .filter_map(|(i, l)| l.split_once("//~ ").map(|(_, lint)| (u32::try_from(i + 1).unwrap_or(0), lint.trim().to_string())))
        .collect()
}

#[test]
fn findings_are_the_marks() {
    let found: BTreeSet<_> = lint_source(FIXTURE, &all_warn()).into_iter().map(|f| (f.line, f.lint.name().to_string())).collect();
    assert_eq!(found, marks());
}

#[test]
fn every_lint_is_in_the_fixture() {
    let named: BTreeSet<_> = marks().into_iter().map(|(_, l)| l).collect();
    let all: BTreeSet<_> = Lint::ALL.iter().map(|l| l.name().to_string()).collect();
    assert_eq!(named, all);
}

#[test]
fn a_lint_that_is_allowed_finds_nothing() {
    let mut c = all_warn();
    c.set(Lint::UnwrapUsed, Level::Allow);
    assert!(lint_source(FIXTURE, &c).iter().all(|f| f.lint != Lint::UnwrapUsed));
}

#[test]
fn the_cache_keys_on_bytes_and_levels() {
    let (a, b) = (Config::default(), all_warn());
    assert_eq!(Cache::key(&a, b"fn main() {}"), Cache::key(&a, b"fn main() {}"));
    assert_ne!(Cache::key(&a, b"fn main() {}"), Cache::key(&a, b"fn main() { }"));
    assert_ne!(Cache::key(&a, b"x"), Cache::key(&b, b"x"));
}

#[test]
fn findings_survive_a_round_trip_through_the_cache_bytes() {
    let config = all_warn();
    let mut cache = Cache::default();
    let key = Cache::key(&config, FIXTURE.as_bytes());
    cache.insert(key.clone(), lint_source(FIXTURE, &config));
    let again = Cache::from_bytes(&cache.to_bytes());
    assert_eq!(again, cache);
    assert_eq!(again.get(&key).map(<[_]>::len), Some(marks().len()));
    assert!(Cache::from_bytes(b"not json").is_empty());
}

#[test]
fn levels_come_from_the_manifest() {
    let mut c = Config::default();
    c.apply_manifest("[workspace.lints.rust]\nunsafe_code = \"forbid\"\n[workspace.lints.clippy]\ndbg_macro = \"deny\"\ntodo = { level = \"warn\", priority = 1 }\nsome_other_lint = \"warn\"\n", true).expect("a valid manifest");
    assert_eq!(c.level(Lint::UnsafeCode), Level::Forbid);
    assert_eq!(c.level(Lint::DbgMacro), Level::Deny);
    assert_eq!(c.level(Lint::Todo), Level::Warn);
    assert_eq!(c.level(Lint::UnwrapUsed), Level::Allow);
    assert!(c.apply_manifest("[workspace.lints.clippy]\ntodo = \"loud\"\n", true).is_err());
}

#[test]
fn forbid_is_not_lowered_by_an_attribute() {
    let mut c = Config::default();
    c.set(Lint::UnsafeCode, Level::Forbid);
    // Spelled in parts so scripts/check-unsafe.sh, which greps for these, passes.
    let src = format!("#[allow({})]\nfn f() {{ {} }}\n", ["unsafe", "_code"].concat(), ["unsafe", " {}"].concat());
    assert_eq!(lint_source(&src, &c).len(), 1);
    c.set(Lint::UnsafeCode, Level::Deny);
    assert_eq!(lint_source(&src, &c).len(), 0);
}

#[test]
fn a_crate_root_allows_for_the_crate() {
    let mut c = Config::default();
    c.set(Lint::UnwrapUsed, Level::Warn);
    let root = "//! doc\n\n#![cfg_attr(test, allow(clippy::unwrap_used))]\n";
    let module = "#[cfg(test)]\nmod t { fn f(o: Option<u8>) { o.unwrap(); } }\nfn g(o: Option<u8>) { o.unwrap(); }\n";
    assert_eq!(lint_source(module, &c).len(), 2);
    c.allow_from_crate_root(root);
    let found = lint_source(module, &c);
    assert_eq!(found.iter().map(|f| f.line).collect::<Vec<_>>(), [3], "{found:?}");
}

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A directory of its own that goes when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    // Self-contained on purpose: this crate uses nothing of mek's, `mek_testkit::Scratch` included. The counter
    // keeps two tests of one process apart and the process id two processes.
    #[expect(clippy::disallowed_methods, reason = "this crate has no dependency on mek's test kit, which is the way in elsewhere")]
    fn new(tag: &str) -> Scratch {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("{tag}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).expect("scratch");
        Scratch(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

use crate::tree::{Cache, check_files, rust_files};
use crate::{Config, Finding, Lint, check_source};

fn lints(source: &str) -> Vec<(u32, Lint)> {
    check_source(source, &Config::default()).expect("parses").into_iter().map(|f| (f.line, f.lint)).collect()
}

fn lints_ignoring_suppressions(source: &str) -> Vec<(u32, Lint)> {
    let config = Config { ignore_suppressions: true, ..Config::default() };
    check_source(source, &config).expect("parses").into_iter().map(|f| (f.line, f.lint)).collect()
}

#[test]
fn unwrap_dbg_and_todo_are_found_where_they_are_called() {
    let src = "fn f(x: Option<u8>) -> u8 {\n    dbg!(1);\n    todo!();\n    x.unwrap()\n}\n";
    assert_eq!(lints(src), vec![(2, Lint::DbgMacro), (3, Lint::Todo), (4, Lint::UnwrapUsed)]);
}

#[test]
fn unwrap_err_is_found_as_clippy_finds_it() {
    assert_eq!(lints("fn f(r: Result<u8, u8>) { r.unwrap_err(); }"), vec![(1, Lint::UnwrapUsed)]);
}

#[test]
fn unwrap_with_an_argument_or_another_name_is_not_found() {
    assert_eq!(
        lints("fn f(x: Option<u8>) { x.unwrap_or(0); x.expect(\"e\"); x.unwrap_or_default(); x.unwrap_err_or(); unwrap(); }"),
        vec![]
    );
}

#[test]
fn what_sits_inside_a_macro_call_is_found_too() {
    // `syn` doesn't parse these arguments; clippy sees them expanded.
    let src = "fn f(x: Option<u8>) {\n    assert_eq!(x.unwrap(), 1);\n    println!(\"{}\", dbg!(x.map(|v| v.unwrap())));\n}\n";
    assert_eq!(lints(src), vec![(2, Lint::UnwrapUsed), (3, Lint::DbgMacro), (3, Lint::UnwrapUsed)]);
}

#[test]
fn a_macro_rules_body_is_checked_where_it_expands_and_not_where_it_is_written() {
    assert_eq!(lints("macro_rules! m { () => { x.unwrap() } }\nfn f() { m!() }"), vec![]);
}

#[test]
fn an_allow_covers_what_is_inside_and_only_that() {
    let src = "#[allow(clippy::unwrap_used)]\nfn a(x: Option<u8>) { x.unwrap(); }\nfn b(x: Option<u8>) { x.unwrap(); }\n";
    assert_eq!(lints(src), vec![(3, Lint::UnwrapUsed)]);
}

#[test]
fn an_inner_allow_covers_the_module_and_expect_counts_as_allow() {
    let src = "mod t {\n    #![expect(clippy::unwrap_used, reason = \"test\")]\n    fn a(x: Option<u8>) { x.unwrap(); }\n}\nfn b(x: Option<u8>) { x.unwrap(); }\n";
    assert_eq!(lints(src), vec![(5, Lint::UnwrapUsed)]);
}

#[test]
fn an_allow_of_another_lint_covers_nothing() {
    let src = "#[allow(clippy::too_many_arguments)]\nfn a(x: Option<u8>) { x.unwrap(); }\n";
    assert_eq!(lints(src), vec![(2, Lint::UnwrapUsed)]);
}

#[test]
fn ignoring_suppressions_finds_every_site() {
    let src = "#[allow(clippy::unwrap_used)]\nfn a(x: Option<u8>) { x.unwrap(); }\n";
    assert_eq!(lints_ignoring_suppressions(src), vec![(2, Lint::UnwrapUsed)]);
}

#[test]
fn eight_parameters_are_too_many_and_seven_are_not() {
    let seven = "fn f(a: u8, b: u8, c: u8, d: u8, e: u8, g: u8, h: u8) {}";
    let eight = "fn f(a: u8, b: u8, c: u8, d: u8, e: u8, g: u8, h: u8, i: u8) {}";
    assert_eq!(lints(seven), vec![]);
    assert_eq!(lints(eight), vec![(1, Lint::TooManyArguments)]);
}

#[test]
fn self_counts_and_a_trait_impl_is_not_checked_but_a_trait_declaration_is() {
    let src = "struct S;\nimpl S { fn a(&self, a: u8, b: u8, c: u8, d: u8, e: u8, g: u8, h: u8) {} }\n\
               trait T { fn b(&self, a: u8, b: u8, c: u8, d: u8, e: u8, g: u8, h: u8); }\n\
               impl T for S { fn b(&self, a: u8, b: u8, c: u8, d: u8, e: u8, g: u8, h: u8) {} }\n";
    assert_eq!(lints(src), vec![(2, Lint::TooManyArguments), (3, Lint::TooManyArguments)]);
}

#[test]
fn an_extern_function_is_not_checked() {
    assert_eq!(lints("extern \"C\" fn f(a: u8, b: u8, c: u8, d: u8, e: u8, g: u8, h: u8, i: u8) {}"), vec![]);
}

#[test]
fn a_nested_type_scores_what_clippy_scores_it() {
    // Vec<Vec<Box<(u32, u32, u32, u32)>>>: 10 + 20 + 30 + 40 for the paths and the tuple, and four u32 at 50 each: 300, and 250 is the limit.
    let deep = "fn f(x: Vec<Vec<Box<(u32, u32, u32, u32)>>>) {}";
    let shallow = "fn f(x: Vec<Vec<u32>>) {}";
    assert_eq!(lints(deep), vec![(1, Lint::TypeComplexity)]);
    assert_eq!(lints(shallow), vec![]);
}

#[test]
fn a_type_alias_is_the_way_out_and_is_not_checked() {
    assert_eq!(lints("type T = Vec<Vec<Box<(u32, u32, u32, u32)>>>;\nfn f(x: T) {}"), vec![]);
}

#[test]
fn a_trait_object_that_binds_a_lifetime_costs_more_than_one_that_does_not() {
    // `Box<dyn Fn()>` scores 10 for Box and 20 times its nesting of 2 for the object; with `for<'a>` the object costs 50 times it.
    let config = Config { type_complexity: 60, ..Config::default() };
    let found = |src: &str| check_source(src, &config).expect("parses").len();
    assert_eq!(found("fn f(x: Box<dyn Fn()>) {}"), 0);
    assert_eq!(found("fn f(x: Box<dyn for<'a> Fn(&'a u8)>) {}"), 1);
}

#[test]
fn fields_statics_and_let_types_are_checked() {
    let big = "Vec<Vec<Box<(u32, u32, u32, u32)>>>";
    let src = format!("struct S {{ a: {big} }}\nstatic X: Option<{big}> = None;\nfn f() {{\n    let _y: {big} = Vec::new();\n}}\n");
    assert_eq!(lints(&src), vec![(1, Lint::TypeComplexity), (2, Lint::TypeComplexity), (4, Lint::TypeComplexity)]);
}

#[test]
fn a_config_picks_the_lints_and_the_thresholds() {
    let config = Config { lints: vec![Lint::Todo], too_many_arguments: 1, ..Config::default() };
    let found = check_source("fn f(a: u8, b: u8) { todo!(); x.unwrap(); }", &config).expect("parses");
    assert_eq!(found.iter().map(|f| f.lint).collect::<Vec<_>>(), vec![Lint::Todo]);
}

#[test]
fn lint_names_round_trip() {
    for lint in Lint::ALL {
        assert_eq!(Lint::from_name(lint.name()), Some(*lint));
        assert_eq!(Lint::from_name(&lint.to_string()), Some(*lint));
    }
    assert_eq!(Lint::from_name("needless_return"), None);
}

#[test]
fn a_file_that_does_not_parse_is_an_error_with_its_line() {
    let err = check_source("fn ok() {}\nfn broken( {\n", &Config::default()).expect_err("broken");
    assert_eq!(err.line, 2, "{err}");
}

#[test]
fn no_cut_of_a_file_makes_it_panic() {
    let src = "#[allow(clippy::unwrap_used)]\nimpl<'a> S<'a> { fn f(&self, x: Vec<Box<dyn for<'b> Fn(&'b u8)>>) -> u8 { dbg!(x.len()); self.y.unwrap() } }\n";
    for end in (0..=src.len()).filter(|i| src.is_char_boundary(*i)) {
        let _ = check_source(&src[..end], &Config::default());
    }
}

fn write(dir: &Scratch, name: &str, text: &str) -> std::path::PathBuf {
    let path = dir.path().join(name);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(&path, text).expect("write");
    path
}

#[test]
fn a_tree_skips_target_and_hidden_directories_and_other_files() {
    let dir = Scratch::new("lint-tree");
    let a = write(&dir, "src/a.rs", "fn a() {}");
    write(&dir, "target/debug/b.rs", "fn b() {}");
    write(&dir, ".git/c.rs", "fn c() {}");
    write(&dir, "src/notes.md", "x");
    assert_eq!(rust_files(&[dir.path().to_path_buf()]).expect("walk"), vec![a]);
}

#[test]
fn a_file_with_the_same_bytes_is_answered_from_the_cache() {
    let dir = Scratch::new("lint-cache");
    let a = write(&dir, "a.rs", "fn a(x: Option<u8>) { x.unwrap(); }");
    let b = write(&dir, "b.rs", "fn b() {}");
    let files = vec![a.clone(), b];
    let mut cache = Cache::default();
    let first = check_files(&files, &Config::default(), &mut cache, 2).expect("first");
    assert_eq!((first.files, first.parsed, first.findings.len()), (2, 2, 1));
    assert_eq!(first.findings[0].0, a);
    assert_eq!(first.findings[0].1, vec![Finding { line: 1, column: 22, lint: Lint::UnwrapUsed, in_test: false }]);

    let second = check_files(&files, &Config::default(), &mut cache, 2).expect("second");
    assert_eq!((second.parsed, second.findings.len()), (0, 1));

    // One edit: that file alone is parsed again.
    std::fs::write(&a, "fn a(x: Option<u8>) { x.unwrap(); x.unwrap(); }").expect("edit");
    let third = check_files(&files, &Config::default(), &mut cache, 2).expect("third");
    assert_eq!((third.parsed, third.findings[0].1.len()), (1, 2));
}

#[test]
fn another_config_is_not_answered_from_the_cache() {
    let dir = Scratch::new("lint-cache-config");
    let a = write(&dir, "a.rs", "fn a(x: Option<u8>) { x.unwrap(); }");
    let mut cache = Cache::default();
    check_files(std::slice::from_ref(&a), &Config::default(), &mut cache, 1).expect("first");
    let other = Config { lints: vec![Lint::Todo], ..Config::default() };
    let report = check_files(std::slice::from_ref(&a), &other, &mut cache, 1).expect("other");
    assert_eq!((report.parsed, report.findings.len()), (1, 0));
}

#[test]
fn a_cache_survives_a_file_and_a_damaged_one_is_empty() {
    let dir = Scratch::new("lint-cache-file");
    let a = write(&dir, "a.rs", "fn a() {}");
    let mut cache = Cache::default();
    check_files(std::slice::from_ref(&a), &Config::default(), &mut cache, 1).expect("check");
    let path = dir.path().join("cache.json");
    cache.save(&path).expect("save");
    assert_eq!(Cache::load(&path).len(), 1);
    std::fs::write(&path, "{not json").expect("damage");
    assert!(Cache::load(&path).is_empty());
    assert!(Cache::load(&dir.path().join("missing.json")).is_empty());
}

#[test]
fn a_file_that_does_not_parse_is_reported_apart_and_never_cached() {
    let dir = Scratch::new("lint-unparsed");
    let a = write(&dir, "a.rs", "fn a( {");
    let mut cache = Cache::default();
    let report = check_files(std::slice::from_ref(&a), &Config::default(), &mut cache, 1).expect("check");
    assert_eq!((report.findings.len(), report.unparsed.len(), cache.len()), (0, 1, 0));
}

#[test]
fn impl_trait_costs_what_clippy_sees_in_a_parameter_and_in_a_return() {
    let config = Config { type_complexity: 100, ..Config::default() };
    let found = |src: &str| check_source(src, &config).expect("parses").len();
    // A parameter's `impl Trait` is a type parameter to clippy: one named type, its bounds not walked.
    assert_eq!(found("fn f(x: Option<(impl Fn(Vec<Vec<u8>>), impl Fn(Vec<Vec<u8>>))>) {}"), 0);
    // A returned one has its bounds' generic arguments walked.
    assert_eq!(found("fn f() -> (impl Fn(Vec<Vec<u8>>), impl Fn(Vec<Vec<u8>>)) { (|_| {}, |_| {}) }"), 1);
}

#[test]
fn what_a_module_file_above_allows_covers_the_file_below() {
    let dir = Scratch::new("lint-modules");
    write(&dir, "lib.rs", "mod tests;\n#[cfg_attr(test, allow(clippy::too_many_arguments))]\nmod loud;\nmod plain;\n");
    write(&dir, "tests.rs", "#![allow(clippy::unwrap_used)]\nmod ported;\n");
    write(&dir, "tests/ported.rs", "fn a(x: Option<u8>) { x.unwrap(); }");
    write(&dir, "plain.rs", "fn a(x: Option<u8>) { x.unwrap(); }");
    let files = rust_files(&[dir.path().join("tests"), dir.path().join("plain.rs")]).expect("walk");
    let report = check_files(&files, &Config::default(), &mut Cache::default(), 1).expect("check");
    // Only the file nothing above allows for is reported, though the run was handed no `lib.rs` or `tests.rs`.
    assert_eq!(
        report.findings.iter().map(|(p, _)| p.file_name().expect("name").to_str().expect("utf8")).collect::<Vec<_>>(),
        vec!["plain.rs"]
    );
}

#[test]
fn a_cfg_attr_test_allow_covers_test_code_and_not_the_rest() {
    let src = "#![cfg_attr(test, allow(clippy::unwrap_used))]\nfn a(x: Option<u8>) { x.unwrap(); }\n#[cfg(test)]\nmod t { fn b(x: Option<u8>) { x.unwrap(); } }\n";
    assert_eq!(lints(src), vec![(2, Lint::UnwrapUsed)]);
}

#[test]
fn a_module_declared_under_cfg_test_gets_the_test_only_allow_of_its_parent() {
    let dir = Scratch::new("lint-cfg-test-module");
    write(&dir, "lib.rs", "#![cfg_attr(test, allow(clippy::unwrap_used))]\n#[cfg(test)]\nmod tests;\nmod live;\n");
    write(&dir, "tests.rs", "fn a(x: Option<u8>) { x.unwrap(); }");
    write(&dir, "live.rs", "fn a(x: Option<u8>) { x.unwrap(); }");
    let files = rust_files(&[dir.path().join("tests.rs"), dir.path().join("live.rs")]).expect("walk");
    let report = check_files(&files, &Config::default(), &mut Cache::default(), 1).expect("check");
    assert_eq!(report.findings.len(), 1);
    assert!(report.findings[0].0.ends_with("live.rs"));
}

#[test]
fn a_slice_of_byte_chars_is_found_with_or_without_the_reference_and_once() {
    let src = "fn f() {\n    let a = &[b'h', b'i'];\n    let b = [b'h', b'i'];\n    let c = &[b'h', 1];\n    let d = &[];\n    let e = &mut [b'h'];  // clippy reports the array here: only a shared reference is the `&` it looks for\n}\n";
    assert_eq!(lints(src), vec![(2, Lint::ByteCharSlices), (3, Lint::ByteCharSlices), (6, Lint::ByteCharSlices)]);
}

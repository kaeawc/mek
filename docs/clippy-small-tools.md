# Clippy replacement, small tools

[#352](https://github.com/tinkworks/mek/issues/352), part of [#351](https://github.com/tinkworks/mek/issues/351).
The owner's budget: CI lint in 60 s or less, preferably 1 s. Question: which of clippy's checks can small,
single-purpose tools run in milliseconds to seconds per change, and how much of what clippy catches on
auto-mobile-oss/simee do they cover?

All numbers were measured on 2026-12-19 on one VM with 4 vCPUs (3.9 GB of RAM at the time of the clippy runs),
on simee at commit `4e5dbd7` (1,825 Rust files, 1,624 of them in the root workspace: 758,593 lines, 35.0 MB),
with Rust 1.99.1, simee's pin. Every build had `CARGO_INCREMENTAL=0` and `CARGO_PROFILE_DEV_DEBUG=0`. Timings
are wall clock from the shell, three runs each unless said. Nothing here is an estimate unless it says so.

## What was found

1. **A tool that parses syntax only runs the whole of simee in 1.5 s on 4 cores, one file in 10 ms, and a
   changed file with a warm cache in 0.1 s.** It is a prototype, [`crates/nagz`](../crates/nagz):
   six lints, the three that simee configures (`unwrap_used`, `dbg_macro`, `todo`) and three it suppresses or
   that failed in CI (`too_many_arguments`, `type_complexity`, `byte_char_slices`). Against clippy on the same
   tree it reports 3,906 of clippy's 3,907 `unwrap_used` sites, all 37 `too_many_arguments` and all 3
   `type_complexity` ([fidelity](#fidelity-against-clippy)).
2. **Syntax is 8% of clippy's default lints** (38 of 492 are early passes), but it is where the lints that
   fail in practice are: of 600 failed `ci.yml` runs on simee, 3 failed on a clippy lint, and two of the three
   lints (`too_many_arguments`, `byte_char_slices`) are decidable on one file; the third (`duplicate_mod`) on
   the module tree. 203 of the 210 `#[allow(clippy::..)]` in the tree are for `unwrap_used`,
   `too_many_arguments` and `type_complexity`.
3. **The other 92% is not syntax**: 376 lints (76%) have a type query in their check, 77 more have none that a
   search finds (an upper bound for "names and structure only") and 1 is MIR. For them the floor is real clippy: it is
   0.75 s when nothing changed, 1.2 s for a one-file change in a leaf crate and 12 s for simee's 8,700-line
   binary, but 89 to 111 s for a change to `sim-core`, which 27 other crates depend on. A cold run is 119 to 144 s.
4. **Skipping reverse dependencies whose input interface did not change would save about 15 s of that 89 s**,
   not most of it: `sim-core`'s own two units end at 73.8 s. It is worth doing, in one-unit, but it is not the
   order-of-magnitude win.
5. **Faster code generation would not move the lint budget.** Of 468 s of summed unit time in a cold clippy
   run, 32 s (7%) is native code generation (build scripts and the proc macros they build); clippy's own units
   only type-check. Note for [#359](https://github.com/tinkworks/mek/issues/359).

**Recommended, and decided.** The owner's decision on [#363](https://github.com/tinkworks/mek/issues/363): keep
iterating on [tinkworks/nagz](https://github.com/tinkworks/nagz) until it matches clippy, with no coverage traded
for speed. So nothing here proposes to drop a lint: a lint that needs rustc is work for a later tier, and
[the census](#lint-census) (also as [`census.json`](clippy-small-tools/census.json), one object per lint) orders
the parity work. In that order: the syntax tier first, the 38 early-pass lints, starting with the ones that fire
or fail on simee; then the lints with no type query found; then the type tier. Real clippy on the crates a change
reaches (#341) stays the gate until nagz is at parity, and the interface skip in one-unit (tinkworks/one-unit#63)
is worth a fifth of a wide change's time, not more.

## Lint census

Clippy 1.99.0's source (`rust-clippy` tag `rust-1.99.0`, the clippy of rustc 1.99.1), 829 lints. A lint is
**syntax** when its pass is an `EarlyLintPass`: it runs on the AST, before types exist; that count is exact
(it is what clippy itself says). The other buckets are a search of the lint's own check file, so the rest is
bounded, not exact: **type query found** means it calls `typeck_results`, `expr_ty`, `implements_trait`,
`is_type_diagnostic_item` or the like, so it needs types for certain; **no type query found** is an upper
bound for what names and structure could do (it counts `todo`, `dbg_macro`, `too_many_arguments` and
`type_complexity` correctly, and `manual_map` wrongly); **MIR** uses `optimized_mir`, `mir_promoted` or
borrowck data.

| group | lints | syntax (early pass) | no type query found | type query found | MIR | manifest |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| correctness | 67 | 3 | 10 | 54 | 0 | 0 |
| suspicious | 85 | 11 | 15 | 59 | 0 | 0 |
| style | 158 | 15 | 32 | 111 | 0 | 0 |
| complexity | 144 | 9 | 19 | 116 | 0 | 0 |
| perf | 38 | 0 | 1 | 36 | 1 | 0 |
| **default (the five above)** | **492** | **38** | **77** | **376** | **1** | **0** |
| pedantic | 145 | 6 | 22 | 117 | 0 | 0 |
| nursery | 52 | 2 | 6 | 41 | 3 | 0 |
| restriction | 135 | 23 | 42 | 70 | 0 | 0 |
| cargo | 5 | 0 | 0 | 0 | 0 | 5 |

The 38 default lints that need only syntax: `almost_complete_range`, `builtin_type_shadow`,
`crate_in_macro_def`, `double_parens`, `duplicate_mod`, `empty_line_after_doc_comments`,
`empty_line_after_outer_attr`, `excessive_nesting`, `inconsistent_digit_grouping`, `int_plus_one`,
`just_underscores_and_digits`, `let_with_type_underscore`, `mistyped_literal_suffixes`,
`mixed_case_hex_literals`, `multi_assignments`, `multiple_bound_locations`, `needless_arbitrary_self_type`,
`needless_else`, `needless_pub_self`, `nonstandard_macro_braces`, `octal_escapes`, `option_env_unwrap`,
`possible_missing_comma`, `possible_missing_else`, `precedence`, `redundant_at_rest_pattern`,
`redundant_field_names`, `redundant_pattern`, `redundant_static_lifetimes`, `single_component_path_imports`,
`suspicious_assignment_formatting`, `suspicious_else_formatting`, `suspicious_unary_op_formatting`,
`tabs_in_doc_comments`, `unneeded_wildcard_pattern`, `unsafe_removed_from_name`, `unusual_byte_groupings`,
`zero_prefixed_literal`.

The census is [`clippy-small-tools/census.tsv`](clippy-small-tools/census.tsv), made by
`python3 -I docs/clippy-small-tools/census.py <rust-clippy checkout> > census.tsv`.

**simee's own settings.** Its `[workspace.lints.clippy]` is not empty: `dbg_macro = "deny"`, `todo = "warn"` and
`unwrap_used = "warn"` (all `restriction`, so not in the default groups) on top of the defaults, and
`-D warnings`. Its rustc lints: `unsafe_code = "forbid"` (a keyword: syntax only), `unused_must_use = "deny"`
(needs types), `unexpected_cfgs` (needs the cfg names and features: manifest and syntax). `-D warnings` also
makes every default rustc lint an error (`dead_code`, `unused_imports`, `unused_variables`: names and
liveness), which no syntax tool covers; `cargo check` does, and has to stay.

## What fires on simee

The issue asked for clippy over the parents of simee's last ~500 merged pull requests. That counts what
reached `main`, which is clean by construction, and 500 builds do not fit this VM. Two measurements stand in:

**What reached CI.** The logs of every failed `ci.yml` run, newest first from 2026-12-19 back to 2026-12-01: 600
runs, 1,058 failed-job logs (`gh api repos/auto-mobile-oss/simee/actions/workflows/ci.yml/runs?status=failure`,
then each failed job's log, keeping `-D <lint> implied by -D warnings`).

| what failed | runs |
| --- | ---: |
| a test | 390 (by search of the logs; most failures) |
| a rustc or rustdoc lint under `-D warnings` (`rustdoc::private_intra_doc_links` 21, `broken_intra_doc_links` 16, `dead_code` 8, `unused_mut` 3, `rustdoc::invalid_html_tags` 2, `unused_imports` 1, `unused_variables` 1) | 51 |
| a compile error on another target (`E0308`, `E0369`...) | 42 |
| `--locked` refused a lockfile | 16 |
| **a clippy lint: `duplicate_mod` 1, `too_many_arguments` 1, `byte_char_slices` 1** | **3** |

What the local pre-push hook caught before CI is not in these logs.

**What the code had to silence.** `grep` for `allow(`/`expect(`/`warn(`/`deny(` of `clippy::` in the tree: 210
sites, 152 `unwrap_used`, 45 `too_many_arguments`, 6 `type_complexity`, 2 `unnecessary_cast` and 1 each of
`undocumented_unsafe_blocks`, `question_mark`, `permissions_set_readonly_false`,
`missing_transmute_annotations`, `manual_unwrap_or`. Clippy under `--force-warn` for the five lints below, which
reports a site whatever covers it, found 3,907 `unwrap_used`, 37 `too_many_arguments` and 3 `type_complexity`
sites on Linux, and no `dbg_macro` or `todo`.

**Every default lint, run under `--force-warn`** (all five default groups plus `unwrap_used`, `dbg_macro` and `todo`,
`cargo clippy --all-targets --profile ci --message-format=json`, 85.8 s warm; distinct file and line): only 8 lints
report anything on simee on Linux. `unwrap_used` 3,907, `too_many_arguments` 37, `type_complexity` 3,
`missing_transmute_annotations` 2, and 1 each of `manual_unwrap_or`, `question_mark` and `unnecessary_cast`;
`self_assignment` reports 1,134 more, all in `apps/simee/src` from derive-generated code whose own `#[allow]`
`--force-warn` overrides, so it is counted apart. The other 484 default lints have no site on this tree, so simee
can score parity for 7 of them and fixtures must do it for the rest, as nagz's scoreboard does.
[`census.json`](clippy-small-tools/census.json) holds this per lint, for the scoreboard: `lint`, `group`, `pass`,
`tier`, `simee_sites`, `ci_failed_runs` (of the 600), `suppression_sites`, `in_prototype`, plus rustc and rustdoc
lints with their `ci_failed_runs`. `missing_transmute_annotations`, `manual_unwrap_or`, `question_mark` and
`unnecessary_cast` are late lints with a type query: later-tier work, not dropped.

## Real clippy on simee

`cargo clippy --locked --all-targets --profile ci -- -D warnings`, simee's first Linux lint step. The six sets
CI runs, and their reach, are [#341](https://github.com/tinkworks/mek/issues/341)'s.

| run | run 1 (s) | run 2 (s) | run 3 (s) |
| --- | ---: | ---: | ---: |
| cold: empty target directory | 143.8 (a log download shared the VM) | 121.2 | 119.3 |
| warm: nothing changed | 0.84 | 0.75 | 0.67 |
| one comment line in `sim-aap/src/lib.rs` (36 lines, no dependents) | 1.36 | 1.17 | 1.25 |
| ... a private function in it | 1.27 | 1.32 | 1.35 |
| one comment line in `apps/simee/src/main.rs` (8,675 lines, no dependents) | 12.95 | 12.98 | 11.91 |
| ... in `sim-api/src/lib.rs` (1,985 lines, 4 dependents re-checked) | 52.5 | 52.9 | 53.7 |
| ... in `sim-core/src/lib.rs` (28 dependents; 27 re-checked) | 111.6 | 108.2 | 106.7 |
| a private function added to `sim-core` | 98.4 | | |
| a public function added to `sim-core` | 90.2 | | |
| the same `sim-core` edit under `--timings` | 88.9 | | |

One run each for the last three rows, so they say only that the edit's kind does not change the picture:
a comment, a private function and a public one all re-check the same 27 crates.

The `--timings` report of that last run: `sim-core`'s own units (`check` 26.3 s and `check-test` 49.9 s) end at
73.8 s of the 88.4 s; the 27 dependents add 181.9 unit-seconds spread over the 4 CPUs. So an interface-aware skip
of the dependents, which cargo does not do (a comment-only edit still re-checks every dependent), saves up to
14.6 s here, 17%, and more where there are fewer cores.

**Where a cold run's time goes** (`--timings`, one run, 124.6 s wall, 467.8 summed unit seconds):

| what | units | unit seconds |
| --- | ---: | ---: |
| clippy on the workspace's own crates (`check` and `check-test`) | 224 | 308.3 (66%) |
| dependencies, type-checked only (`rmeta`) | 215 | 122.3 (26%) |
| build scripts run (`aws-lc-sys`'s C compiler is 36.1 s of it) | 33 | 37.2 (8%) |
| of the above, native Rust code generation: build scripts compiled (8.3 s) and the proc macros and build dependencies they need (24.1 s) | 57 | 32.4 (7%) |

(The last row is a subset of the first three.) Code generation is on the lint path only for what must run on
the host, and a warm run has none of it.

## The prototype: `nagz` (the staging copy)

[`crates/nagz`](../crates/nagz): `syn` (without macros, printing or `proc-macro`) parses each file;
one walk reports the lints. Nothing of mek's is used, per the owner's decision of 2026-12-19, and it is a
workspace member only until it moves ([what moves](#what-moves-to-tinkworksnagz)).

```
nagz [--lint NAME].. [--ignore-suppressions] [--cache FILE] [--too-many-arguments N] [--type-complexity N] [PATH]..
```

Exit 0 nothing found, 1 findings, 2 nothing to check. A finding is `path:line:column: error: clippy::name`.

- **Lints:** `byte_char_slices`, `dbg_macro`, `todo`, `too_many_arguments` (clippy's threshold 7, `self` counts, a
  trait impl and an `extern` function are skipped as clippy skips them), `type_complexity` (clippy's score and
  threshold 250, ported from `clippy_lints::types::type_complexity`, including that an `impl Trait` in a
  parameter is a named type and one in a return is walked), `unwrap_used` (`.unwrap()` and `.unwrap_err()`).
- **What a macro hides.** `syn` leaves a macro's arguments as tokens, and clippy sees them expanded. The tool
  scans the tokens for `.unwrap()` and `dbg!`/`todo!`, so `assert_eq!(x.unwrap(), 1)` is found. A
  `macro_rules!` body is skipped: clippy checks it where it expands.
- **Suppression.** `#[allow]` and `#[expect]` on the item or any enclosing one, inner `#![allow]`, and the files
  below: an `#![allow]` at the top of `tests.rs` covers `tests/ported.rs`, found by the paths rustc looks at
  (also from a run over the one file). `#![cfg_attr(test, allow(..))]` covers code that exists only in a test
  build (`#[cfg(test)]`, `#[test]`, a `mod` declared under them). Without this, the default run reported 719
  findings on simee where clippy reports none; with it, 0 of 1,624 files.
- **Parallel and cached.** Every core takes files from one queue. With `--cache FILE`, a file's answer is kept
  under the SHA-256 of its bytes and of the settings: a file seen again is not parsed.

### Times

`target/release/nagz` on simee's root workspace (`apps crates xtask`: 1,624 files), files already in the
OS page cache:

| run | min (s) | median (s) | max (s) |
| --- | ---: | ---: | ---: |
| whole tree, 4 threads | 1.467 | 1.538 | 1.611 |
| whole tree, 1 thread (`taskset -c 0`) | 5.666 | 5.703 | 5.799 |
| the whole checkout, 1,825 files, 4 threads | 1.950 | 1.971 | 2.028 |
| one file, no cache | 0.009 | 0.010 | 0.010 |
| every file in the cache, nothing changed | 0.067 | 0.072 | 0.080 |
| one file changed, the rest in the cache (260 KB cache file) | 0.093 | 0.102 | 0.104 |

The tree takes 1.5 s, not under the preferred 1 s: parsing 35 MB with `syn` is 5.7 s of CPU. A change to a few
files takes 0.1 s with the cache or in a fresh run over just those files (plus the module files above them).
A lexer in place of `syn` would be faster; it would lose the structure that `too_many_arguments` and
`type_complexity` read, so the next lints decide it.

### Fidelity against clippy

Clippy 1.99.1 on the same tree with `--all-targets --profile ci --message-format=json -- --force-warn
clippy::unwrap_used --force-warn clippy::dbg_macro --force-warn clippy::todo --force-warn
clippy::too_many_arguments --force-warn clippy::type_complexity` (98.99 s warm; `--force-warn` reports a site
an `#[allow]` covers), against `nagz --ignore-suppressions .`, compared by lint, file and line, over the
1,557 files clippy compiled ([`clippy-small-tools/compare.py`](clippy-small-tools/compare.py)):

| lint | clippy sites | nagz | both | missed | extra |
| --- | ---: | ---: | ---: | ---: | ---: |
| `unwrap_used` | 3,907 | 3,983 | 3,906 | 1 | 77 |
| `too_many_arguments` | 37 | 37 | 37 | 0 | 0 |
| `type_complexity` | 3 | 3 | 3 | 0 | 0 |
| `dbg_macro`, `todo`, `byte_char_slices` | 0 | 0 | 0 | 0 | 0 |

- **Missed (1):** a `.unwrap()` in a multi-line `assert!` of `xcode.rs`, which the tool puts on another line
  (the same file has the one extra there that is not behind a `cfg`).
- **Extra (77):** all in files clippy compiled but whose code sits behind a `cfg` or a feature this run left out
  (`emu-hvf`'s Apple-only test, `sim-api`'s `openh264` tests). The tool does not read `cfg`, so one pass covers
  every target and feature set; clippy needs one run per set (simee runs six). Those sites are real on the
  other sets.
- **Not read:** `[lints]` in `Cargo.toml` and `clippy.toml` (a crate that sets `unwrap_used` to `allow` is
  linted anyway: simee's separate `desktop` workspace gave 555 findings for that reason), `#[path]`, and so
  `duplicate_mod`.
- **Not exact:** `unwrap_used` reports any `unwrap` with no arguments, whatever the receiver; clippy only an
  `Option` or `Result`. On simee that costs nothing. `byte_char_slices` ignores clippy's skip of an array with a
  comment inside. The first three rows of the table hold no `dbg_macro`, `todo` or `byte_char_slices` site in
  simee to compare, so those lints are checked by the tool's own tests.

**Seeded.** Eight violations appended to `sim-aap`: one for each of the six lints, a `len() == 0` and a `&Vec`
parameter. Clippy took 4.9 s and failed `lib` and `lib test`; its first 20 lines of output named `unwrap_used`,
`dbg_macro`, `todo`, `too_many_arguments`, `byte_char_slices`, `len_zero` (which needs types) and the unused
variables of the seeded functions (`type_complexity` was past the 20 lines I read; run alone, clippy reports it too). `nagz` reported the six in 0.03 s.

### Coverage report

| tool | lints | CI failures it would have caught (3 in 600 runs) | `allow` sites in the tree | time per change |
| --- | --- | --- | --- | --- |
| `nagz` today | 6 of 492 default, plus `unwrap_used`, `dbg_macro` and `todo` from simee's settings | 2 of 3 | 203 of 210 | 0.01 to 0.1 s; 1.5 s for the whole tree |
| `nagz` with the module tree and the other early passes | 6 + 38 = 44 | 3 of 3 | 203 of 210 | about the same |
| clippy on the crates a change reaches (#341) | all | 3 of 3 | 210 of 210 | 1 s to 111 s here |

## Persistent analysis

A resident `cargo check`: cargo's own state on disk already is that, and its floor is 0.75 s for no change and
1.2 s for a leaf crate; the rest is the crate's own check (12 s for `apps/simee`, 74 s for `sim-core`). A
daemon that holds rustc's state is not possible, because rustc discards it per invocation; a daemon that holds
rust-analyzer's database is a different front end, which checks none of clippy's lints and therefore belongs to
the rewrite track ([#353](https://github.com/tinkworks/mek/issues/353)).

One measurement of rust-analyzer 1.99.1 on the same tree: `rust-analyzer diagnostics --disable-build-scripts
--disable-proc-macros --severity weak .` took 149.3 s and 3.6 GB of memory at its peak (one run, a cold start of
the process), and printed 5,283 diagnostics: 2,463 `inactive_code`, 17 `needless_return` and 1 `filter_map_next`
that carry a clippy name, which clippy itself does not report on this tree, and no other clippy lint. A warm
database would answer a one-file change faster; this run does not measure that, and the memory is the VM's
whole budget. It does not make a case for rust-analyzer as the type tier of the small tools.

## Skip what can't change

Two kinds of skip are measured above. A file whose bytes are unchanged keeps its answer: 0.07 s for the
whole tree, 0.1 s with one file changed. A crate whose interface is unchanged does not make its dependents run
again: cargo does not do that (27 re-checks for a comment), and the saving on `sim-core` is up to 17%
(above). The reach plan (`plan({ reach })`) already says which crates a change touches; the skip needs a hash of
a crate's public interface next to it, which is the one-unit part ([issue](#follow-ups)).

## What moves to tinkworks/nagz

Nothing is pushed to [tinkworks/nagz](https://github.com/tinkworks/nagz) from here: the move is its own task, on
the repository scaffolded from rust-build. `crates/nagz` here is the staging copy. It uses no mek crate, has its
own `main`, and keeps its tests inside the crate (its own scratch directory, no `mek_testkit`). The full-rewrite
track's crate of the same name ([#369](https://github.com/tinkworks/mek/pull/369), now moving there as
tinkworks/nagz#4) is on `ra_ap_syntax`, with levels read from `Cargo.toml`; this one is on `syn`. The lints do not
drop in as text, because the syntax trees differ, so what moves is:

1. **The lints' rules and tests**, to be ported onto its tree: `type_complexity` as clippy scores it (`impl
   Trait` as a parameter is a named type, in a return it is walked), `byte_char_slices`, `unwrap_err` with
   `unwrap`, the reporting position clippy uses (the start of the whole expression for a method call), and 30
   tests that say each.
2. **Suppression through the module tree and `cfg_attr(test, ..)`**, which took the default run on simee from 719
   findings to 0 (clippy: 0). It is [tinkworks/nagz#2](https://github.com/tinkworks/nagz/issues/2)'s first test:
   #369 reported 79 extra findings from the same two causes. `src/tree.rs` has it (`module_parents`,
   `inherited`).
3. **The comparison with clippy's `--force-warn`** (`compare.py`) and **the census** (`census.py`,
   `census.tsv`, `census.json`), for its parity scoreboard.

What this copy lacks and nagz has: levels from `Cargo.toml`, `unsafe_code`, `needless_return`,
`redundant_field_names`, a fixture checked against real clippy. When the port is done, `crates/nagz` here is
deleted with its lines in `MODULE.bazel`, `BUILD.bazel` and AGENTS.md; its dependencies (`clap`, `proc-macro2`
with `span-locations`, `ring`, `serde`, `serde_json`, `syn` with `full`, `parsing`, `visit`) are written out in
nagz's own `Cargo.toml`.

## Follow-ups

Already filed and not repeated: tinkworks/nagz#2 (module tree and `cfg`), tinkworks/nagz#3 (type tier spike),
[#367](https://github.com/tinkworks/mek/issues/367) (mek's function), one-unit#63 (interface skip). This track's
numbers are in comments on them. New: the early-pass lints, ordered by the census
([#373](https://github.com/tinkworks/mek/issues/373)), and the port above
([#374](https://github.com/tinkworks/mek/issues/374)).

# CI

CI is three jobs in one workflow, `ci.yml`, for pull requests and pushes to main. One Rust job
compiles the workspace once; more of them would each compile it again.

| Job | What |
| --- | --- |
| `check` | rustfmt, clippy (default and all features), docs, every test, the data-layer tests on Postgres 17 and Valkey 8 |
| `policy` | what compiles nothing: workflows, shell scripts, spelling, links, `unsafe`, `repo-rules.toml`, `cargo deny` (with RustSec advisories), `cargo shear`, TLC |
| `ci` | red if either failed. The one check to require |

`deploy.yml` adds one job after CI passes on main ([hosting.md](hosting.md)).

The repository is public, so CI runs strangers' code. It has a read-only token and no secret, and
only a push to main writes a cache.

A pull request runs only the steps its files can affect: `scripts/ci/changes.sh` decides as the
first step, so a docs-only change still reports green. `mek-classify` holds the same
rules in Rust, and its tests fail when the two disagree or when a test reads a file whose change
would skip that test. Main runs everything, and the crash model of the runs (`mek-runs`) on Postgres for
twelve seeds instead of one, which takes about 12 seconds more (`MEK_TEST_LONG`). Pushes to main coalesce: while a run goes, the newest
push waits and replaces an older waiting one.

## What was cut

The template runs these; mek doesn't. The right column is how to do it by hand.

| Cut | Why | By hand |
| --- | --- | --- |
| `Release`, `Changelog`, the `semver` job | nothing is published | |
| `App broker`, `CI tick` | they serve the template's own automation | |
| `Template`, `Strip` | they test the template itself | |
| `Hosts` (macOS, Windows), `i686`, cross-target clippy | mek runs on x86_64 Linux only | `scripts/cross-clippy.sh <target>` |
| `Web` and the browser tests | there is no web app | |
| `integration` on Postgres 15, 16 and 18 | Neon runs one major; `check` has 17 | `MEK_TEST_DATABASE_URL=... cargo t` |
| `features` (each feature alone) | two feature sets are built: the default and all | |
| `coverage` | a second full build | `make coverage` |
| `build` | the deploy builds the image | `make docker-dev` |
| `Properties` (nightly) | nobody watches a nightly run here yet | `make props`, `scripts/verify.sh tla-all` |
| `Stress` (weekly) | the same | `make stress` |
| `Reads` (strace after each merge) | a second test run | `mek-classify trace --help` |
| `Audit` (daily) | `cargo deny` checks advisories on every run, and Dependabot alerts cover the quiet days | `cargo deny check advisories` |
| `Devup` | tests the local compose stack | `mek devup up` |
| `Interaction limits` | it needs a token with admin rights | the repository's Settings, Moderation options |
| Kani | no crate has harnesses, and no job would run them | `scripts/verify.sh kani` |
| Self-hosted runners | mek has none | |

## Main is red

The `ci` job's summary lists the merges the run covers. Run the failed step locally at each one,
then fix forward on a branch. A red main deploys nothing.

## Caches

`check` starts with [ci-setup](https://github.com/kaeawc/ci-setup), which fetches the code, the toolchain and
the dependencies at the same time. If a cache fails, it warns and the job goes on without it.

Only a push to main saves, after everything passed, and only what ci-setup didn't find:

- **The toolchain**, keyed on `rust-toolchain.toml`.
- **The dependencies**, keyed on `rust-toolchain.toml`, `Cargo.lock`, every `Cargo.toml` and
  `.cargo/config.toml`. When one of them changes, but not the toolchain, a run starts from the nearest entry,
  and main saves a new one. mek's own crates are cleaned out first: they change with every merge.

A new entry keeps the crates that the last one had, so it grows until the toolchain changes
([ci-setup#17](https://github.com/kaeawc/ci-setup/issues/17)). To start over, delete the entries:

```bash
gh cache list --key deps- --json id --jq '.[].id' | xargs -n1 gh cache delete
```

Dependabot doesn't propose ci-setup's updates: a release's tag still runs the release before it. Pin the
commit after it by hand.

## A broken target dir

An odd build failure is often a broken cache, not broken code. `scripts/ci/recover.sh <command>`
runs a cargo step, matches a failure's stderr against the table, applies that row's fix once, says
what it did, and retries once. Locally: `scripts/ci/recover.sh cargo clippy --all-targets`.

| Signature | Fix | Retry |
| --- | --- | --- |
| `E0460` "found possibly newer version of crate", `E0786` invalid metadata | `cargo clean -p` each crate named | once |
| an ICE or panic mentioning `rustc_incremental` or the dep graph | delete every profile's `incremental/` | once |
| `E0463` can't find crate for `core`/`std` | none: `rustup target add <triple>` is missing | never |
| rustdoc "invalid template", a `trait.impl` file, or a failure to modify `doc/` | delete the `doc` directories | once |
| "No space left on device" | prune every `incremental/` | only if that freed space |
| "Blocking waiting for file lock" | none: report who holds the lock | never |

Anything else, an ordinary compile error or a failing test, fails as it would have.

## Tool versions

Every tool CI installs is pinned in `ci/tools.txt`, which `make tools` and `scripts/lint.sh` use
too. Bump by editing the line. Actions are pinned by commit; Dependabot proposes updates monthly.

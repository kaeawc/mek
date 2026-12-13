# CI

How CI is laid out, what a red main means and how to forward-fix it.

## The model

- **Pull requests** get fast feedback. A PR's newer push cancels its older run. Each Rust job
  decides as its first step whether the PR touched anything Rust can see
  (`scripts/ci/changes.sh`); a docs- or web-only PR skips the steps, and the job still reports
  success, so required checks stay green. The decision is a step, not a separate `changes` job: a
  `needs:` would put a whole job in front of `test`, the critical path. The same step gates the
  formal checks (TLC in `scripts`, loom in `test`) on their own files
  ([verification.md](verification.md#placement)). `crates/mek-classify` holds the same rules in
  Rust (a test fails when the two disagree on any tracked path) and audits the files code reads
  from the checkout: a test that reads a path whose change would skip the Rust jobs fails
  (`mek-classify audit`). Reads it can't see in the source, through a variable, are declared in
  `ci/runtime-reads.txt`. On main, the `Reads` workflow runs the tests under strace and reports
  each path a test read that the scan and the declarations miss (`mek-classify trace`).
- **Left to main**: a pull request gets `fmt`, `scripts`, `lint`, `deny`, `semver` and `test`
  (Linux, default features). These run after the merge instead, and what they catch is fixed forward:
  - `features`: every feature combination
  - `integration`: every supported Postgres major, and Valkey
  - `coverage`
  - `build`: the release binary
  - Kani (in `lint`), for the crates the last commit changed
  - the macOS and Windows tests (`hosts.yml`)
  - the browser tests, and that the generated TypeScript types match (`e2e` in `web.yml`) <!-- strip:web -->

  A change aimed at one of these can ask for it before merging:
  `scripts/ci/dispatch.sh ci integration <branch>`. For Kani that is `ci lint <branch>`, which runs
  every harness (at a commit from before 2026-12-13 it runs none).
- **Bazel**: BuildBuddy can run tests and clippy as a second, optional check ([bazel.md](bazel.md)). <!-- strip:bazel -->
- **Main** is checked after the merge, and runs are **coalesced**. Every push to main joins one
  concurrency group that never cancels a running run. While a run is going, the next push waits;
  a newer push replaces the waiting one. So one run covers every merge since the last finished
  run, CI never falls behind, and no run is wasted on a commit that's already been superseded.
- **The `ci` job** of `ci.yml` is the one check to require. It is red if any job failed or was
  cancelled, or if a dispatch ran no job at all (a misspelled name, or `semver`, which only runs on
  pull requests); green if the rest passed or were skipped. On main it also writes the coalesced
  range to the run summary: which merges this run covers, what the previous verdict was, and, when
  main just turned red, the commands to bisect it.
- **Merge queue**: `ci.yml` also runs on `merge_group`, like a push to main (never cancelled,
  every job but `semver` and Kani). To turn it on in a derived repository: Settings → Rules → Rulesets → the default
  branch → "Require merge queue", and require the `ci` check.

## Main is red: forward-fix

1. Open the red run's summary. It lists the merges since the last finished run and which jobs
   failed.
2. Find the first bad commit by running only the failed job at a commit in that range:

   ```bash
   scripts/ci/dispatch.sh ci test <sha>
   ```

   `scripts/ci/dispatch.sh <workflow> <jobs> [ref]` runs any job of `ci`, `web`, `miri`, `hosts`, `template` or
   `strip` alone, at any branch, tag or commit, without a push. It sends a `repository_dispatch` event, which
   needs only Contents write (what a cloud agent session has); the same inputs (`jobs`, `ref`) are
   on each workflow's "Run workflow" button for `workflow_dispatch`. Dispatched runs get their own
   concurrency group, so they never delay or displace main's run, and they don't save caches.
   A dispatch runs main's workflow file on the ref's tree, so at a commit older than a script or
   action that file uses (`.github/actions/toolchain`, say), the job fails at that step. For
   those commits, push a branch at the commit and run the workflow on that branch with
   `workflow_dispatch` (the "Run workflow" button, that branch selected): its run uses the branch's
   own workflow file. That takes Actions write, which a cloud agent session doesn't have.
3. Fix forward on a branch. If the failed job is one that pull requests skip, run it on the branch
   before merging: `scripts/ci/dispatch.sh ci coverage <branch>`.

Job ids: `ci`: `fmt`, `scripts`, `lint`, `features`, `deny`, `test`, `integration`, `coverage`,
`build`. `web`: `web`, `e2e`. `miri`: `miri`. `hosts`: `macos`, `windows`. `template`:
`template`. `strip`: `strip`. Several at once: `fmt,lint`; everything: `all`.

The `Hosts` workflow runs the tests on macOS and Windows (CI runs them on Linux and only lints the
other hosts' `cfg` arms). It isn't part of the `ci` check: a host-only failure is fixed forward.
The `Template` workflow checks that `scripts/template/init.py` still renames the whole tree
([docs/template.md](template.md)); also outside `ci`, also fixed forward.

The `Reads` workflow runs the tests under strace after each merge and writes to its run summary
every repository path a test opened, stat'ed or ran that a change could skip (`skippable`: the
reader passes on a pull request and main breaks later) or that nothing declares (`undeclared`:
safe under today's rules, but missing from the job's input set). Fix a finding by reading the
path through `repo_file`, or by declaring it in `ci/runtime-reads.txt`; a skippable one also needs
the path to run the Rust jobs (`rules.rs` and `changes.sh`). For now it reports and stays green;
it fails on a finding once main's report is clean. Locally:

```bash
cargo nextest run --cargo-profile ci --no-run
strace -f -qq -y -e signal=none -s 400 -e "trace=$(cargo run -q -p mek-classify -- trace --syscalls)" \
  -o target/strace.txt cargo nextest run --cargo-profile ci
cargo run -q -p mek-classify -- trace target/strace.txt --report
```

The `Strip` workflow strips throwaway copies of the template to fewer components
([strip.md](strip.md)): on main, every preset builds, tests and passes `cargo deny`; on a PR, only
the strip and its leftover check run, unless the PR changes the strip tool. Not part of the `ci`
check either.

`lint` also lints the macOS and Windows code. Those two targets' standard libraries download while
the cache restores and the first clippy runs (`scripts/cross-clippy.sh --prefetch`).

`integration` is one job, not one per Postgres major. The tests take about a second on each major
and the setup and build before them about 30 s, so one job builds once and runs the tests on every major in turn, also
after one failed ([C26](benchmarks.md#ci-wall-time)). Each extra job would also have to get a runner of its own: when the account's
runners are all busy, a run waits for its unluckiest job.

It starts Postgres and Valkey from a step, `scripts/ci/services.sh start`, rather than
as job `services:`. Job services start before the first step, even when no Rust changed. The step
pulls and starts them in the background while the job compiles: one Postgres per major side by
side, major 17 on port 5417. `services.sh wait` then blocks until all are healthy. It fails at once
on a failed pull or a container that stops or turns unhealthy, and after 120 s otherwise. Postgres's
health check asks over TCP, which the image's first-start setup server doesn't listen on.

## Caches

`Swatinem/rust-cache` saves only from main's own runs (pushes, or the schedule for scheduled
workflows; never PRs, dispatches or the merge queue) and never on failure (no
`cache-on-failure`): a cancelled or failed run would otherwise save a half-built entry that every
later run restores. Each job has its own `shared-key`.

The entries below follow the same rule, each restored with `actions/cache/restore` and saved by an
explicit `actions/cache/save` that runs only on a main push:

- **The pinned toolchain** (`.github/actions/toolchain`): the `rust-toolchain.toml` channel's
  directory under `~/.rustup/toolchains`, keyed on that file. Linux jobs on the root toolchain use
  it (`grep -rl actions/toolchain .github/workflows` lists them); only `ci.yml`'s `fmt` job saves,
  so jobs don't race for one key. On a hit `rustup show active-toolchain` finds the toolchain and
  nothing is installed: the key hashes the file that names the components, so a hit has them.
  The entry is saved as soon as the install succeeds, so a job that fails later still saves a
  complete entry, never a half-built one. `release.yml` installs with rustup and restores no
  cache, so a release never builds from a cache entry; a workflow on another toolchain file (a
  nightly) keeps plain rustup.
<!-- strip:web begin -->
- **The Playwright browser** (web `e2e`): `~/.cache/ms-playwright`, keyed on the installed
  Playwright version. `playwright install-deps --dry-run` simulates the apt install of its whole
  list and names what's missing. A missing library installs the whole list; missing fonts alone
  (the runner image lacks Playwright's CJK, Thai and X fonts) don't, since e2e runs headless,
  compares no screenshots and renders Latin text only. A test that needs those scripts, or a
  screenshot comparison, has to install them.
<!-- strip:web end -->

Budget: 8 GB of GitHub's 10 GB per repository (past 10 GB it evicts the least recently used
entries, CI's own included). The daily `Audit` workflow's `cache` job deletes superseded entries,
older copies of a key whose lockfile hash moved on, then fails above the budget with a table of
groups by size (`scripts/ci/cache-budget.sh`). Over budget: drop or narrow the biggest group's
`shared-key` sharing, or save it from fewer jobs.

## A broken target dir

An odd build failure is often a broken cache, not broken code, and `cargo clean` pays a full cold
rebuild to fix it. Most broken caches have a known signature and a narrow fix.
`scripts/ci/recover.sh <command>` runs a cargo step, matches a failure's stderr against the table,
applies that row's fix once, says what it did, and retries once. CI wraps the clippy, doc and test
steps in it. Locally: `scripts/ci/recover.sh cargo clippy --all-targets`; `--classify <stderr`
only names the signature.

| Signature | Fix | Retry |
| --- | --- | --- |
| `E0460` "found possibly newer version of crate", `E0786` invalid metadata | `cargo clean -p` each crate named (not the toolchain's own), in the step's profile | once |
| an ICE or panic mentioning `rustc_incremental` or the dep graph; "failed to write bytecode" | delete every profile's `incremental/` | once |
| `E0463` can't find crate for `core`/`std` | none: `rustup target add <triple>` is missing | never |
| rustdoc "invalid template", a `trait.impl` file, or a failure to modify `doc/` (simee #1507: a truncated `trait.impl` JS file) | delete `target/doc` and `target/*/doc` | once |
| "No space left on device" | prune every `incremental/`, and each `target/<triple>/` this job didn't build (needs `target-cap.sh stamp` at setup); report free space | only if that freed space |
| "Blocking waiting for file lock" | none: report who holds the lock, never delete it | never |

Anything else, an ordinary compile error or a failing test, fails as it would have: retrying it
changes nothing. Fixes only remove paths inside the target dir (`CARGO_TARGET_DIR`, else
`target/`), and nothing when the target dir is a symlink. Removing `incremental/` keeps cargo's
fingerprints, so the retry recompiles only what changed. CI's `ci` profile sets
`incremental = false`, so in CI the `incremental/` rows find nothing: the ICE row fails without a
retry, and so does a full disk, with nothing to prune. They apply to local and
`dev`-profile builds.

### A persistent target dir

A runner that keeps one target dir between jobs (a self-hosted machine, `CARGO_INCREMENTAL=1`)
needs a size cap, and a cap that empties the whole dir costs the next job a cold rebuild. On
simee's runners most of such a dir was `incremental/` state for crates the last job never
compiled (simee#3232). `scripts/ci/target-cap.sh` caps it narrowly:

- `target-cap.sh stamp` at job setup marks when the job started.
- `target-cap.sh enforce 60G` at job end does nothing under the cap. Over it, it removes each
  crate's `incremental/` dir the job didn't touch, then, if still over, each `target/<triple>/`
  the job didn't build. Only if still over does it empty the dir.

Without a stamp it can't tell what the job touched, so over the cap it empties the dir. It removes
nothing through a symlink, outside the target dir, or from a dir without cargo's `CACHEDIR.TAG`.
"Touched" is a modification time after the stamp, so a file system with coarse times may count a
crate compiled in the stamp's first second as untouched. This repository's CI runs on hosted
runners with a fresh target dir, so nothing here calls it yet.

## Security advisories

The daily `Audit` workflow checks main's lockfiles and keeps one issue open while something is wrong.
`scripts/ci/audit.sh` runs each check and tells three results apart: clean, advisories found, and
broken, when the check itself couldn't run. The issue says "not checked" for a broken one. A pull
request that changes the workflow, the script or the pinned tools runs the checks too. It goes red only for a broken
one, so an advisory published that day doesn't block it.

## Tool versions

Every tool CI installs is pinned in `ci/tools.txt`; `scripts/ci/tools.sh` turns it into
`taiki-e/install-action` and `cargo binstall` arguments, so CI, `make tools` and
`scripts/lint.sh` run the same versions. A tool missing from the file fails the step instead of
installing the latest. Bump by editing the line.

System packages go through `scripts/ci/apt-install.sh <package>...`, never a bare
`apt-get install`: no recommends, no fsync per file, no man-db index rebuild, and a timing line
in the log. On simee the same flags took apt steps from 40–48 s to 7–14 s per job (kaeawc/simee#2647,
a shared CI runner). A large tool with a deep dependency tree is better as a pinned static download
with a SHA-256 check, its version in `ci/tools.txt`.

## Non-Rust lint

`scripts/lint.sh` (`make lint-scripts`, CI job `scripts`): actionlint (with shellcheck over every
`run:` block), shellcheck over `*.sh`, typos in US English (`_typos.toml`), zizmor at medium and
above (offline: the online audits can't read private action repositories), relative links in every
tracked `*.md` (`scripts/ci/links.py`: the file exists and the `#anchor` is a heading there; no
fetching, so a flaky site can't fail a PR), and the scripts' own `*.test.sh`. Locally a missing
tool is skipped; CI passes `--require`. Not adopted: shfmt (a style-only rewrite of every script)
and yamllint (actionlint already parses every workflow).


## Self-hosted runners

For `ci.yml`'s pull request jobs, see the next section. The Hosts workflow can run its macOS or Windows tests on the repository's own machines. Set the
repository variable `MACOS_RUNNER_POOL` or `WINDOWS_RUNNER_POOL` to the pool's labels as a JSON
array (`["self-hosted","macOS","ARM64"]`); unset, the job uses the hosted runner. The `route`
job (`scripts/ci/runner.sh`, tested by `runner.test.sh`) picks the runner, and uses the pool only
when all three hold:

- the variable is set;
- `github.repository` is the one in `.github/home-repository`. A fork or a transferred copy keeps
  the workflow and can set the same variable, and its jobs would wait for runners it doesn't have;
- the code is the repository's own: a pull request from a fork stays hosted, so outside code never
  runs on the pool's machines.

A repository variable alone isn't a guard, so the name check stays. When it fails, the run gets
a warning naming the expected and the actual repository instead of quietly moving to hosted runners
(found only on the bill). After a transfer or rename, update `.github/home-repository` with the
rest of [the transfer checklist](template.md#transferring-the-repository). Each route decision
is an annotation on the run: a notice when the pool is used or a fork PR is kept off it.

## Pull requests in a VM on your Mac

Off by default. `scripts/ci/vm.py` can run your own pull requests' `ci.yml` jobs in throwaway Linux
VMs on an Apple silicon Mac, with the tools installed and main's build already in `target/`. The
jobs' commands take about 11 s there, on a busy laptop, after an edit that rebuilds every crate
([C21](benchmarks.md#ci-wall-time)). It needs [Lima](https://lima-vm.io), and `gh` signed in as an
admin of the repository.

```bash
scripts/ci/vm.py bake     # build the base VM, a few minutes
scripts/ci/vm.py serve    # serve jobs until Ctrl-C
```

`serve` keeps one clone of the base booted. It sets the repository variable `LINUX_VM_POOL` to your
login when that clone is ready, and deletes the variable when it ends. Each `runs-on` in `ci.yml`
that reads the variable sends a pull request there only if you opened it, from a branch of this
repository, and you started the run. Everything else, forks and Dependabot included, uses GitHub's
machines.

For each such run, `serve`:

1. checks with GitHub's API that the run is a pull request, from this repository, started by you;
2. registers a just-in-time runner for each job that waits for one, good for one job, with a label
   that names the run;
3. starts them in the booted clone, and boots the next one;
4. deletes the clone when the run ends, and the runners that got no job.

While nothing runs, the base catches up with main's code and tools, at most every 10 minutes. After a
change to `ci/vm/lima.yaml` or `ci/vm/provision.sh`, run `bake` again. Two runs go at once,
each with 8 CPUs and 12 GiB.

**What protects the Mac, and what doesn't.** This repository is public, and a fork can edit `runs-on`
in its own pull request.

- **Approval is the first barrier.** Keep "Require approval for all external contributors" on in
  Settings → Actions, and read a fork's workflow changes before you approve a run.
- Step 1 never registers a runner for a fork's run. But the labels can be read from public run ids,
  so a job of an approved fork run can already be waiting for the label when your run's runner comes.
  Only approval prevents that.
- In the VM, a hook checks the job's event and kills the runners when it isn't yours. A workflow that
  expects the hook can get around it, so don't count on it.
- Code that gets that far runs beside your run's other jobs, as the same user. It can change their
  results, so **it could turn your `ci` check green**. Main still checks everything after the merge.
- It stays in the VM, which is deleted after the run, mounts nothing of the Mac and forwards no port.
  Jobs have no sudo, and a firewall that only root can change refuses them private networks, the
  Mac's `localhost` included. Names still resolve through the Mac's resolver.

**What differs from GitHub's machines.** The VM is arm64, so x86_64-only code is first compiled on
main. A pull request that changes a pinned tool or toolchain installs its own version first
(`scripts/ci/vm-tools.sh`).

**When the Mac sleeps or `serve` is killed**, the variable stays on and new runs wait for it. Either
start `serve` again, or turn the pool off with `scripts/ci/vm.py off`, then cancel the waiting runs
and run them again. `status` shows what is there, and `delete` removes every VM.

## Running the dependency tools locally

- `cargo hack --no-dev-deps` rewrites every `Cargo.toml` while it runs and restores the copies it
  took at start when it exits: don't edit manifests while it runs, or the edits are lost.
- `cargo shear --fix` has removed dev-dependencies that tests do use. Run `cargo shear` (report
  only) and fix by hand; run the tests after any manifest change.

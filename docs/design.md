# Design

mek answers one question for every push: may this merge? It reuses what it already knows, and runs
the rest on machines it starts. Only step 1 of the [order](#order) is built, and the pipeline below
really runs, against stand-ins, in mek's tests. [Reference](#reference), the second half, is for looking
things up.

**Decided** by the owner:

- Pipelines are [psychoscript](https://github.com/anomalyco/psychoscript) programs. No YAML.
- The interface is [Rune](https://github.com/anomalyco/rune), on the desktop and in the browser.
- mek links its tools as crates: one-unit, repo-rules, ci-verdict, lock-rules, release-plan and,
  when it is released, ci-setup. It doesn't download them.
- A pipeline says what it wants done, never with which version of a tool. Updating a tool means
  releasing mek.
- Runners cost at most $25 a month. mek enforces it and then leaves the jobs to GitHub's runners.

Everything else is a **proposal**.

## From a push to a result

1. GitHub sends a webhook. mek checks its signature before it parses the body, stores the delivery
   once and answers.
2. mek reads the pipeline file and runs it. Each call of one of mek's functions is a job.
3. A job with the same inputs as one that passed before gets that answer. Its inputs are the files it
   can read, its arguments and mek's version, which fixes the version of every tool.
4. Some jobs need only paths and a few files from GitHub's API, and mek answers them itself. For the
   others it starts one machine for the whole run.
5. Each job gets a check on the commit. The required one, `mek`, is mek's own verdict.

**The program can't make a run green.** mek does, when the program ended well, no call was refused,
and every job it called for passed. A program that ignores a failure, forgets an `await` or calls for
nothing is red.

## A pipeline

[The one for kaeawc/rust-build](../apps/mek/tests/pipelines/rust-build.js):

```js
// What a pull request to kaeawc/rust-build has to pass.
const { rust, tla, loom } = await plan({
  // A change here runs every check. So does a file that nothing below covers.
  full: [".github/workflows/ci.yml", "mek/**", "ci/**"],
  nothing: ["docs/**", "changelog.d/**", "web/**", ".claude/**"],
  check: {
    rust: { paths: ["**/*.rs", "**/Cargo.toml", "Cargo.lock", "*.md", "docs/benchmarks.md", "scripts/**", ".github/**"] },
    tla: { paths: ["docs/verification/**", "scripts/verify.sh"] },
    loom: { paths: ["crates/rb-core/src/**", "Cargo.lock", "scripts/verify.sh"] },
  },
});

await Promise.all([
  // Compiles nothing.
  format(),
  format({ files: ["desktop/src/main.rs"] }),
  textLint(),
  repoRules(),
  lockRules({ warn: ["duplicate", "source"], second: "desktop/Cargo.lock" }),
  dependencyPolicy(),
  unusedDependencies(),
  script("scripts/check-unsafe.sh"),
  script("scripts/lint.sh", { args: ["--require", "scripts"] }),
  script("scripts/verify.sh", { when: tla, args: ["--require", "tla"] }),

  // Compiles: only when something the Rust checks read has changed.
  lint({ when: rust }),
  lint({ when: rust, features: "all" }),
  lint({ when: rust, features: "all", target: "aarch64-apple-darwin" }),
  lint({ when: rust, features: "all", target: "x86_64-pc-windows-msvc" }),
  docs({ when: rust, features: "all" }),
  test({ when: rust, env: { PBT_SEED: "20261212" } }),
  script("scripts/verify.sh", { when: loom, args: ["--require", "loom"] }),

  // A crate that is already released must not break its users by accident.
  ...(change.labels.includes("breaking-change") ? [] : [publicApi()]),
]);
```

Everything starts at once and `await` waits for all of it. A job whose `when` says no gets a check
that says why, and no machine. A `when` without a value, such as a misspelled name, is an error and
not a skip.

It is what rust-build's `ci.yml` runs on a pull request, without the leak check around the tests and
the report they upload.

## Whose pipeline runs

The file is `mek/pull-request.js`.

- **Branch in the repository:** the file at the pull request's commit, so a change to it is tried out
  by itself. Only people with write access can push there, and the review shows the change.
- **Fork:** the file at the target branch. The one in the fork isn't read. mek asks GitHub who may
  write; it doesn't believe the webhook about that.

A fork's *code* still runs, in tests and build scripts. So:

- No pipeline and no machine has a secret. A machine gets one token, which reads that commit and
  reports that run's jobs.
- Machines live in a Fly app with a private network of its own, so they can't reach mek's internal
  port, and they never get the database's URL.
- A fork gets no machine until someone with write access approves that exact commit. Until then mek
  answers the jobs that need none, and GitHub's runners do the rest, as today.
- A result from a fork's machine is never reused for anything else: its code could have forged it.

## When mek restarts

Every deploy restarts mek in the middle of something. psychoscript can save a waiting program, but
only the build that saved it can load it, and a deploy is a new build. So mek saves no programs. It
keeps the jobs in Postgres, each under its run, function and arguments, and after a restart runs the
program again from its first line. A call it has seen gets the same job or its answer, so nothing
starts twice; a test does this to the example. Machines run on and report when mek is back.

psychoscript cancels a program's jobs when its run is dropped. mek must not let a shutdown do that.

## The $25 limit

Before it starts a machine, mek books the most that machine can cost, its price times its time limit,
in the same transaction that adds up the month. If the sum would pass $25, no machine starts, and mek
asks GitHub to run the repository's `ci.yml` for that commit. When the machine stops, the booking
becomes what it did cost. A machine ends itself at its time limit, also when mek is down.

Fly lists a machine with 2 CPUs and 4 GB (`performance-2x`, `iad`) at $66 for 30 days, read on
2026-12-13. That is 9 cents an hour: $25 buys about 270 hours. If 8 CPUs cost four times as much, it
buys about 68 hours, two a day.

## The interface

One crate, `app/`, for the desktop and the browser. It opens on what needs a person: what is red, on
main or your pull requests, with the first error. Below that, what is running and for how long, and
the month's spending against $25. A run opens to its jobs, each with its reason, its log and where
its answer came from.

Reading needs a sign-in with GitHub, and the server refuses everyone when that isn't set up.

## Order

1. **One check, no machine.** A signed webhook for a pull request to rust-build, two versions of
   `Cargo.lock` from GitHub's API, lock-rules as a crate, one check posted. No pipeline and no
   database. It already saves rust-build a download.
2. **Pipelines,** with the functions that need no machine: runs and jobs in Postgres, and a job queue
   that sleeps when idle ([hosting.md](hosting.md#how-often-it-asks-the-database)).
3. **Reusing results.**
4. **Machines,** with the $25 limit from the first one, and with `repoRules` and `format`.
5. **The other functions,** posted beside rust-build's `ci.yml` until both always agree. Only then is
   `mek` the required check.
6. **The interface.**

## Questions for the owner

1. May a repository pin its Rust version in `rust-toolchain.toml`, or does mek supply that too?
2. Does a fork get a machine after approval, or never?
3. At the limit, may mek start a repository's `ci.yml`? Its GitHub App then needs to write to Actions.
4. Do mek's server and database count towards the $25, or only the runners?
5. Is the interface only for the owner, or may anyone read the results of a public repository?

# Reference

## What a pipeline can call

Besides the language's own objects, these names are all a program can reach: no network, files,
environment or imports. No function takes a version, a URL, a secret or a shell command.

| Function | Does | With |
| --- | --- | --- |
| `plan(config)` | says which named checks the change needs, and why | ci-verdict, no machine |
| `lockRules({ warn, allowDuplicate, second })` | judges the change to `Cargo.lock` | lock-rules, no machine |
| `release({ changelog })` | decides what merging would release | release-plan, no machine |
| `repoRules()` | checks `repo-rules.toml` | repo-rules |
| `format({ files })` | rustfmt | the repository's toolchain |
| `lint({ features, target })` | clippy, warnings fail | the toolchain |
| `docs({ features })` | rustdoc, broken links fail | the toolchain |
| `test({ features, packages, env })` | the tests | nextest |
| `textLint()` | workflows, shell scripts, spelling, links | pinned in mek's image |
| `dependencyPolicy()`, `unusedDependencies()`, `publicApi()` | cargo-deny, cargo-shear, cargo-semver-checks | pinned in mek's image |
| `script(path, { args })` | runs a file of the repository | |

All but `plan` also take `when`. `change` is data: the pull request's number, commits and labels.

A machine runs mek's own image, so it has the same tools as the server. ci-setup gets it ready.
one-unit isn't a function: mek uses it after main goes red, to find the merge that broke a test.

A `script` is the repository's code, as its tests are, and could download a tool. So a machine's
network closes once the code and the crates are there.

## Limits

| Limit | Value |
| --- | --- |
| Source | 64 KiB |
| Steps | 1,000,000, the same on any machine |
| Computing between two waits | 1 s |
| Memory | 16 MiB |
| Log | 64 KiB |
| Whole run, with its waits | 1 hour |
| Jobs | 40, counted by mek |

A test runs the example under these. One gap: psychoscript can't interrupt a regular expression that
backtracks, so each program gets a thread of its own.

## What each tool must offer

lock-rules 0.4 has all of this, and mek links it. The other four released ones are programs without a
library target, and ci-setup is not released. Each needs a `[lib]`, with the command line (and clap) as
a thin user of it, and public functions that return their answer instead of printing it or exiting. The
logic of the first four is already separate and pure. Read at each `main` on 2026-12-13.

| Tool | Function and input | Answer | What is missing |
| --- | --- | --- | --- |
| ci-verdict | `Config::plan(&self, changed: &[String])` | `Plan`: for each check, `run` and `why` | `Config` from data, not only from TOML text |
| | `judge(&Plan, &BTreeMap<String, Job>)` | `(bool, String)`: green, and the summary | making a `Job` from code |
| lock-rules | `compare(old: &Lock, new: &Lock, allow_duplicate: &[String], warn: &[Kind])` | `Report`: `changes`, `warnings`, `problems` | |
| | `stale(lock: &Lock, with: &Lock, with_name: &str)` | crates compared, and the problems | |
| repo-rules | `Rules::parse(&str)`, `Rules::check(&self, only, paths, read, base)`; `read` gives a file's text | `Checked`: `problems`, `notes` | reading a `Problem`'s place, rule and message |
| release-plan | `decide(&Version, &Event, Option<&Changelog>)`, `manifest::version(&str)` | `Decision`: `mode`, `why`, `version` | reading a `Decision`'s fields |
| one-unit | `test(dir, &Unit, name, extra)`, `affected(dir, base, options)`, `walk(dir, &Unit, name, &Range)` | `Verdict`, and the output | a directory as input (it uses the current one), and output that is returned |
| ci-setup | `ready(&Code, &[Want], &dyn Cache)` | for each part `hit`, `partial`, `miss` or a `Failure` | a cache that isn't GitHub's, which only Actions can reach, and no GitHub outputs |

## What psychoscript costs

mek uses version 0.9.0 without its locale tables. It brings 43 crates, 15 of them its JavaScript
parser. Today it is only a test's dependency, so the server doesn't carry it yet.

| In the server | Without | With |
| --- | --- | --- |
| Binary | 10.5 MB | 18.7 MB |
| Release build from nothing | 157 CPU seconds | 300 |
| `cargo check` from nothing | 46 CPU seconds | 66 |

Medians of 3 runs on an Apple M3 Max, busy with other builds, 2026-12-13, in a copy of mek whose
`main` runs a program: `cargo build --release -p mek --features postgres`, `cargo check` likewise.

Against this repository's rules:

- Licenses and advisories pass, and nothing pulls in aws-lc.
- "One version of every crate" fails once it leaves the tests: its parser uses `phf` 0.14 and
  tokio-postgres 0.13. `deny.toml` then needs an exception for `phf` and `phf_shared`.
- It needs Rust 1.99.1. That is our toolchain, but `rust-version` says 1.99, so that has to rise.

## What Rune costs

- Its smallest web example is 7.9 MB of WebAssembly, 2.1 MB as Brotli, and took 216 CPU seconds and
  1.2 GB of disk to build (one run on an Apple M3 Max, 2026-12-13: `scripts/web-build.sh web-hello`
  at commit `7a70745`, the one rust-build pins). That day's newest commit, `1830f3f`, didn't compile
  for the web.
- It is not on crates.io. It is pinned to a commit, with patches that its users must repeat, so
  `app/` is a workspace of its own, as `desktop/` is in rust-build, and only its own CI step builds it.
- The browser build needs the `wasm32-unknown-unknown` target, Python and the exact `wasm-bindgen`
  version Rune names. mek then serves static files and allows WebAssembly on that one page.
- Rune calls its web target experimental. It draws on a canvas with WebGPU, and without it needs a
  second build or a slower fallback.

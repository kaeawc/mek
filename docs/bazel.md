# Bazel and BuildBuddy

A second way to build and test the workspace, next to Cargo. Bazel reuses the result of any
compile, lint or test whose inputs haven't changed, and BuildBuddy shares those results between
pull requests, main and your machine, and runs the rest on its own machines.

```bash
bazel test //...                    # every crate's unit tests, and the e2e suite
bazel test --config=clippy //...    # the same, plus clippy with warnings as errors
bazel test //crates/mek-core:unit    # one crate
```

`bazelisk` (or a `bazel` that reads `.bazelversion`) is the only thing to install.

## Using BuildBuddy

Put your API key in `user.bazelrc` at the repository root. Git ignores that file; never commit the
key.

```
build --remote_header=x-buildbuddy-api-key=<key>
build --bes_header=x-buildbuddy-api-key=<key>
```

| Flag | What it does |
| --- | --- |
| `--config=cache` | Builds here, sharing results through BuildBuddy's cache |
| `--config=rbe` | Builds and tests on BuildBuddy's x86_64 Linux machines |

CI is `buildbuddy.yaml`: one `bazel` check on every pull request and every commit on main. It
starts once the repository is linked on BuildBuddy's Workflows page. It isn't part of the required
`ci` check.

A pull request from a fork runs main's `buildbuddy.yaml` without the API key, so it can't write to the
shared cache, and the check may fail for lack of one. **Read a fork's `buildbuddy.yaml`, `.bazelrc` and
`MODULE.bazel` before approving its pull request:** an approving review from someone with write access
makes BuildBuddy run the fork's own version with the key.

## Is it faster?

On a 4 vCPU machine ([Z1–Z28](benchmarks.md#cargo-and-bazel)), without BuildBuddy's machines, and with
Cargo set up as in CI (not incremental). A plain `cargo t` on your own machine is incremental, so
Bazel gains less there:

- **Lint: no.** Cargo is faster in every case, and by about 5 times on a new machine after an edit.
- **Tests on a warm machine: yes**, 2.2 s against 4.8 s after editing `mek`.
- **Tests on a new machine: it depends.** Faster when nothing changed, about the same after an
  `mek` edit, slower after an `mek-core` edit.
- **Release build:** about the same after an edit on a warm machine, slower from nothing.
- **Memory and disk:** the background server holds about 630 MB, and the build state takes 3 to 7
  times the disk.

So Cargo stays the required check, and Bazel runs beside it.

## What it covers

Every workspace crate with its default features (plus `conformance` in `mek-jobs`): libraries, the
`mek` binary, unit tests, clippy and the e2e suite. Cargo is still the only one that covers:

- the release scripts' and license e2e tests, which need the host's `cargo`, `python3` or a git
  checkout;
- optional features, macOS and Windows;
- releases. A Bazel-built `mek` reports version 0.0.0.

## Changing things

- **A dependency:** edit `Cargo.toml` as usual. Bazel reads `Cargo.toml` and `Cargo.lock`, so
  third-party crates need nothing else. A dependency on another workspace crate also goes in the
  crate's `BUILD.bazel`.
- **A new crate:** add its `Cargo.toml` to `MODULE.bazel`, a `BUILD.bazel` that calls
  `mek_library` (`bazel/crate.bzl`), and its `:repo_files` to the root `BUILD.bazel`.
- **The toolchain:** `MODULE.bazel` and `rust-toolchain.toml` name the same version.

The e2e test `bazel_names_every_crate_and_the_pinned_toolchain` fails when a crate or the toolchain
version is missing.

`MODULE.bazel.lock` isn't committed: it would change with every `Cargo.lock` update, and
`Cargo.lock` already pins the crates.

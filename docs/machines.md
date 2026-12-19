# Machines

A job that needs a machine runs `mek job` on one: it reads its spec from mek, fetches the source, runs
the spec's `prepare` commands with the network, then its command without, and sends its log and report
back (`crates/mek-machines/src/job.rs`, `apps/mek/src/cmd/job.rs`). The machine is destroyed after.

## From a pipeline

`test({ workspace })` runs the merge's tests on a performance-8x machine paid for by the repository's owner:
`rustup show` and `cargo fetch --locked` with the network, then `cargo nextest run --workspace --locked
--offline --no-fail-fast` with none, for at most 30 minutes. The machine starts when the call is made, so a
pipeline's calls run at once; the check is the report, with the log's end. Without machines (the variables in
[hosting.md](hosting.md)) it answers "no machine", and mek is red. The worker looks at up to 16 pull requests
at once, so one waiting on a machine holds up no other.

`test({ on: "mac" })` runs the same spec on the repository owner's own Mac, through a runner that asks mek for
work ([runners.md](runners.md)): nothing is booked, as it costs mek nothing. With no runner of the owner's
online, it answers at once with no machine. `on: "fly"` is the default.

## The image

[ci/machine/Dockerfile](../ci/machine/Dockerfile), built by each deploy and named by `MEK_MACHINE_IMAGE`
([hosting.md](hosting.md)):

- Ubuntu 24.04, pinned by digest, as GitHub's runners: a tenant's C dependencies build here as there.
- The system packages in [packages.txt](../ci/machine/packages.txt). A pipeline can't install anything;
  a repository that needs a package asks for it there, and adding one is a mek release (owner's choice,
  [#164](https://github.com/tinkworks/mek/issues/164)).
- The Rust toolchains in [toolchains.txt](../ci/machine/toolchains.txt) with clippy and rustfmt, in
  `/opt/rustup`. A repository that pins another installs it in the job's network phase: the machine runs one
  job, so `/opt/rustup` belongs to the job's user.
- cargo-nextest at the version `ci/tools.txt` pins, checked against `ci/tools.sha256`.
- The tools the machine functions run (docs/design.md, "What a pipeline can call"), each in a layer of its own after
  the toolchains': shellcheck, shfmt, actionlint, zizmor and cargo-llvm-cov at `ci/tools.txt`'s versions, checked
  against `ci/tools.sha256`, and Ubuntu's yamllint.
- A `job` user (uid 1001). `mek job` starts as root, hands the source to `job`, and runs every command
  as `job`; the command also gets a network namespace with only loopback (`unshare --net`).

Its layout on the machine: the source in `/work/src`, `HOME` and `CARGO_HOME` in `/work/home`.

## Measured

On 2026-12-19, in a cloud dev container (x86_64), built with `docker build -f ci/machine/Dockerfile .`:

| What | Value |
| --- | --- |
| Image, unpacked | 3.54 GB: packages 1.18 GB, two toolchains 1.3 GB, mek 34 MB, nextest 37 MB |
| Image, gzip -1 (`docker save \| gzip -1 \| wc -c`) | 897 MB: a Fly host pulls this once, then keeps it |
| Cold build | about 3 minutes; a deploy that changes only mek rebuilds the last layers |
| The machine functions' tools (2026-12-19, layers built alone on `ubuntu:24.04` with `docker build`) | 70 MB unpacked: shellcheck 16 MB, shfmt 3.6 MB, actionlint 6 MB, zizmor 40 MB, cargo-llvm-cov 4.6 MB; yamllint 47 MB on a bare Ubuntu with its Python, less here where packages.txt has python3 |
| A job: repo-rules at 03c924e, `cargo fetch --locked` then `cargo nextest run --offline` | 11.4 s in all: spec 4 ms, fetch and unpack 1.4 s, prepare and run 9.4 s; 49 of 50 tests passed |

The test that failed reads `git ls-files`: a tarball has no `.git`. Tests that need git history wait for
mek's own git service ([#185](https://github.com/tinkworks/mek/issues/185)), which gives a real checkout.

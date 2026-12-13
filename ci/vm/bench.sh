#!/usr/bin/env bash
# The commands of ci.yml's pull request jobs, all at once, after an edit in the crate that everything
# depends on: what a job in the pool costs without GitHub's part. `scripts/ci/vm.py bench` runs it
# as `runner` in a fresh clone. `semver` and `ci` only ask GitHub, so they aren't here.
#
#   bench.sh <repository> <core crate's directory>
set -euo pipefail
name=${1#*/} core=$2
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH" CARGO_TERM_COLOR=never CARGO_INCREMENTAL=0
logs=$(mktemp -d)
now() { date +%s%N; }
job() {
  local id=$1 from status=0
  shift
  cd "$HOME/$id/_work/$name/$name"
  printf '\npub fn vm_bench() -> u32 {\n    1\n}\n' >>"$core/src/lib.rs"
  from=$(now)
  "$@" >"$logs/$id" 2>&1 || status=$?
  printf '%s %d.%02d s\n' "$id" $((($(now) - from) / 1000000000)) $((($(now) - from) / 10000000 % 100))
  ((status == 0)) || { tail -20 "$logs/$id"; return 1; }
}
# shellcheck disable=SC2329 # `job` calls it.
lint() {
  cargo clippy --locked --all-targets --profile ci -- -D warnings &&
    cargo clippy --locked --all-targets --all-features --profile ci -- -D warnings &&
    scripts/cross-clippy.sh aarch64-apple-darwin --locked --all-features --profile ci &&
    scripts/cross-clippy.sh x86_64-pc-windows-msvc --locked --all-features --profile ci &&
    RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps --all-features --profile ci
}
start=$(now)
job fmt bash -c 'cargo fmt --all --check && scripts/check-unsafe.sh' &
job scripts scripts/lint.sh --require &
job lint lint &
job deny bash -c 'cargo deny --locked check && cargo shear' &
PBT_SEED=20261212 PBT_FAILURE_DIR=none \
  job test scripts/leak-check.sh cargo nextest run --locked --cargo-profile ci --profile ci &
failed=0
for _ in 1 2 3 4 5; do wait -n || failed=1; done
printf 'all %d.%02d s\n' $((($(now) - start) / 1000000000)) $((($(now) - start) / 10000000 % 100))
exit "$failed"

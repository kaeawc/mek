#!/bin/sh
# Lints the workspace for another target from any host: macOS and Windows code from Linux, or
# Linux code from a Mac. No SDK, cross compiler or linker needed, since clippy stops before
# codegen. Extra arguments go to cargo, e.g.
#   scripts/cross-clippy.sh x86_64-pc-windows-msvc --all-features
# One target per run: for several at once, cargo turns on each dependency's features for all of
# them, which can hide a feature that one target lacks.
#
# `--prefetch <target>...` starts installing the targets and returns at once, so CI can do other
# work meanwhile. The next run waits for it, and installs its target itself if that failed.
#
# Build scripts still run, and ring's compiles C for the target, which would need that target's
# libc headers. A check never links, so scripts/stub-cc.sh stands in for the C compiler and
# archiver and writes empty objects. Never use it for a real build.
set -eu
pending=${RUNNER_TEMP:-${TMPDIR:-/tmp}}/cross-clippy-prefetch
if [ "${1-}" = --prefetch ] && [ $# -ge 2 ]; then
  shift
  mkdir "$pending"
  # Every stream redirected, so the step that calls this ends now. The directory goes last: it is
  # what the next run waits for.
  (rustup target add "$@" || true; rmdir "$pending") </dev/null >/dev/null 2>&1 &
  exit 0
fi
case "${1--}" in
  -*) echo "usage: $0 <target> [cargo args...] | --prefetch <target>..." >&2; exit 2 ;;
esac
target=$1
shift
# Two rustups must not change one toolchain at the same time. Give up after two minutes.
n=0
while [ -d "$pending" ]; do
  n=$((n + 1))
  [ "$n" -le 600 ] || { echo "cross-clippy: $pending is still there; is an install stuck?" >&2; exit 1; }
  sleep 0.2
done
rustup target add "$target" >/dev/null 2>&1 || rustup target add "$target"
stub=$(cd "$(dirname "$0")" && pwd)/stub-cc.sh
t=$(printf '%s' "$target" | tr - _)
export "CC_$t=$stub" "AR_$t=$stub"
exec cargo clippy --target "$target" --all-targets "$@" -- -D warnings

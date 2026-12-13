#!/usr/bin/env bash
# The pre-push gate: CI's own commands, fastest first, only the ones your change can affect,
# stopping at the first failure. Usage: scripts/prepush.sh [--quick] [--all] [--plan]
#   --quick  fmt, host clippy and tests only (still change-aware)
#   --all    every step, whatever changed (what `make ci` runs)
#   --plan   print the steps it would run, run nothing
# Changed files: everything since the merge-base with $PREPUSH_BASE (default origin/main), plus
# uncommitted and untracked files. Prose no test reads runs nothing. Each step prints a whole
# "start" line before it runs (a hung step is named) and its wall time after; a failure prints the
# step's output and a one-line `rerun:` command. Installed as the pre-push hook by
# scripts/install-hooks.sh; skip it once with `git push --no-verify`.
# Left to CI: coverage, Postgres/Valkey integration, per-feature builds, cross-target clippy, semver,
# the formal checks (scripts/verify.sh) and the jobs of the other workflows.
# Portable to macOS's bash 3.2: no associative arrays, no mapfile.
set -euo pipefail

# This file's directory, also when prepush.test.sh sources it.
PREPUSH_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# Steps in run order: cheapest first, so the common failure (formatting) costs seconds.
ALL_STEPS="fmt
fmt-desktop # strip:desktop
script-tests unsafe lint-scripts deny shear clippy clippy-all-features doc
types # strip:web
test
web # strip:web
desktop-clippy desktop-test # strip:desktop
"
QUICK_STEPS="fmt
fmt-desktop # strip:desktop
clippy test"
# The words of a step list, without the strip markers (docs/strip.md).
steps_of() { printf '%s\n' "$1" | sed 's/#.*//' | xargs; }
ALL_STEPS="$(steps_of "$ALL_STEPS")"
QUICK_STEPS="$(steps_of "$QUICK_STEPS")"

# The command for a step: CI's. (CI also runs the tests under leak-check.sh with a fixed PBT_SEED.)
step_cmd() {
  case "$1" in
    fmt) echo "cargo fmt --all --check" ;;
    # rustfmt directly (not cargo fmt) so the desktop workspace's Rune git dep isn't fetched. # strip:desktop
    fmt-desktop) echo "rustfmt --check --edition 2024 desktop/src/main.rs" ;; # strip:desktop
    script-tests) echo "bash scripts/prepush.test.sh" ;;
    # --all only: its findings depend on the installed tools' versions (pins: ci/tools.txt).
    lint-scripts) echo "scripts/lint.sh" ;;
    unsafe) echo "scripts/check-unsafe.sh" ;;
    deny) echo "cargo deny --locked check" ;;
    shear) echo "cargo shear" ;;
    clippy) echo "cargo clippy --locked --all-targets --profile ci -- -D warnings" ;;
    clippy-all-features) echo "cargo clippy --locked --all-targets --all-features --profile ci -- -D warnings" ;;
    doc) echo "RUSTDOCFLAGS='-D warnings' cargo doc --locked --workspace --no-deps --all-features --profile ci" ;;
    types) echo "make types-check" ;; # strip:web
    test)
      if command -v cargo-nextest >/dev/null 2>&1; then
        echo "cargo nextest run --locked --cargo-profile ci --profile ci"
      else
        echo "cargo test --locked --profile ci"
      fi ;;
    web) echo "make web-test" ;; # strip:web
    desktop-clippy) echo "cd desktop && cargo clippy --all-targets --profile ci -- -D warnings" ;; # strip:desktop
    desktop-test) echo "cd desktop && cargo test --profile ci" ;; # strip:desktop
    *) echo "unknown step: $1" >&2; return 2 ;;
  esac
}

# Why a step can't run here (a missing optional tool), or nothing when it can.
step_missing() {
  case "$1" in
    deny) command -v cargo-deny >/dev/null 2>&1 || echo "cargo-deny not installed: make tools" ;;
    unsafe)
      bash -c '((BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 404))' || echo "needs bash 4.4 or newer on PATH" ;;
    shear) command -v cargo-shear >/dev/null 2>&1 || echo "cargo-shear not installed: cargo binstall cargo-shear" ;;
    web) command -v bun >/dev/null 2>&1 || echo "bun not installed" ;; # strip:web
  esac
  return 0
}

# Files that differ from the base: committed since the merge-base, uncommitted, untracked.
# PREPUSH_CHANGED (newline-separated paths, may be empty) replaces the git query, for tests.
changed_files() {
  if [[ -n "${PREPUSH_CHANGED+x}" ]]; then
    printf '%s\n' "$PREPUSH_CHANGED"
    return 0
  fi
  local base mb
  base="${PREPUSH_BASE:-origin/main}"
  if ! mb="$(git merge-base HEAD "$base" 2>/dev/null)"; then
    echo "prepush: no merge-base with $base; checking everything" >&2
    echo "*"
    return 0
  fi
  {
    git diff --name-only "$mb" HEAD
    git diff --name-only HEAD
    git ls-files --others --exclude-standard
  } | sort -u
}

# The steps to run, one per line, for MODE (normal|quick|all) and the changed paths on stdin.
# shellcheck disable=SC2034 # stripping a component (docs/strip.md) removes its flag's only reader
plan_steps() {
  local mode="$1" path paths rust=0 desktop=0 unsafe=0 deny=0 types=0 web=0 self=0 test=0 all=0 steps step
  paths="$(cat)"
  # Tests read files outside the crates too (README.md, AGENTS.md, scripts/): run them for
  # every change CI runs them for.
  [[ "$(printf '%s\n' "$paths" | "$PREPUSH_DIR/ci/changes.sh" --stdin)" == *rust=true* ]] && test=1
  while IFS= read -r path; do
    case "$path" in
      "") ;;
      "*") all=1 ;;
      desktop/*) desktop=1 ;; # strip:desktop
      web/*) web=1 ;; # strip:web
      Cargo.toml | Cargo.lock) rust=1; deny=1; types=1 ;;
      # Before the DTO-crate arm, so a DTO crate's manifest still plans deny.
      crates/mek-server/Cargo.toml | crates/mek-core/Cargo.toml | crates/mek-tokens/Cargo.toml) rust=1; deny=1; types=1 ;;
      crates/*/Cargo.toml | apps/*/Cargo.toml) rust=1; deny=1 ;;
      crates/mek-server/* | crates/mek-core/* | crates/mek-tokens/*) rust=1; types=1 ;;
      crates/* | apps/*) rust=1 ;;
      deny.toml) deny=1 ;;
      rust-toolchain.toml | rustfmt.toml | clippy.toml) rust=1; desktop=1 ;;
       .cargo/* | .config/nextest.toml) rust=1 ;;
      *.rs) rust=1 ;;
      # The unsafe-boundary list lives in AGENTS.md.
      AGENTS.md | scripts/check-unsafe.sh) unsafe=1 ;;
      scripts/prepush.sh | scripts/prepush.test.sh | scripts/install-hooks.sh | .githooks/*) self=1 ;;
    esac
  done <<<"$paths"
  [[ "$mode" == all ]] && all=1
  steps="$ALL_STEPS"
  [[ "$mode" == quick ]] && steps="$QUICK_STEPS"
  for step in $steps; do
    if [[ "$all" == 1 ]]; then echo "$step"; continue; fi
    case "$step" in
      test) [[ "$rust" == 1 || "$test" == 1 ]] && echo "$step" ;;
      fmt | clippy | clippy-all-features | doc) [[ "$rust" == 1 ]] && echo "$step" ;;
      fmt-desktop) [[ "$desktop" == 1 ]] && echo "$step" ;; # strip:desktop
      script-tests) [[ "$self" == 1 ]] && echo "$step" ;;
      unsafe) [[ "$rust" == 1 || "$desktop" == 1 || "$unsafe" == 1 ]] && echo "$step" ;;
      deny) [[ "$deny" == 1 ]] && echo "$step" ;;
      # A source edit can drop a dependency's last use.
      shear) [[ "$rust" == 1 || "$deny" == 1 ]] && echo "$step" ;;
      types) [[ "$types" == 1 ]] && echo "$step" ;; # strip:web
      web) [[ "$web" == 1 ]] && echo "$step" ;; # strip:web
      desktop-clippy | desktop-test) [[ "$desktop" == 1 ]] && echo "$step" ;; # strip:desktop
    esac
  done
  return 0
}

now_ms() {
  if [[ -n "${EPOCHREALTIME:-}" ]]; then
    local us="${EPOCHREALTIME/[.,]/}"
    echo $((10#$us / 1000))
  else
    echo $(($(date +%s) * 1000))
  fi
}

# 1234 -> 1.2s; 125000 -> 2m05s.
fmt_ms() {
  local ms="$1"
  if ((ms >= 60000)); then
    printf '%dm%02ds' $((ms / 60000)) $((ms % 60000 / 1000))
  else
    printf '%d.%ds' $((ms / 1000)) $((ms % 1000 / 100))
  fi
}

# The line after a step: "prepush: clippy ok 12.3s".
timing_line() {
  echo "prepush: $1 $2 $(fmt_ms "$3")"
}

# "ms step" lines on stdin -> "prepush: slowest: test 41.2s, clippy 12.0s, fmt 0.4s" (top 3).
slowest_summary() {
  local out="" ms step
  while read -r ms step; do
    [[ -z "$step" ]] && continue
    out="${out:+$out, }$step $(fmt_ms "$ms")"
  done < <(sort -rn | head -n 3)
  [[ -n "$out" ]] && echo "prepush: slowest: $out"
  return 0
}

# Run one step with its output captured; on failure print the output and how to rerun it.
run_step() {
  local step="$1" cmd start rc=0 log elapsed
  cmd="$(step_cmd "$step")"
  echo "prepush: $step ... start"
  log="$(mktemp)"
  start="$(now_ms)"
  bash -c "$cmd" >"$log" 2>&1 || rc=$?
  elapsed=$(($(now_ms) - start))
  if [[ "$rc" == 0 ]]; then
    timing_line "$step" ok "$elapsed"
  else
    cat "$log"
    timing_line "$step" FAILED "$elapsed"
    echo "rerun: $cmd"
  fi
  rm -f "$log"
  TIMINGS="${TIMINGS}${elapsed} ${step}"$'\n'
  return "$rc"
}

# Run the planned steps in order, stopping at the first failure.
run_plan() {
  local plan="$1" step why rc=0 start
  TIMINGS=""
  if [[ -z "$plan" ]]; then
    echo "prepush: nothing to check (no file this gate covers changed)"
    return 0
  fi
  start="$(now_ms)"
  for step in $plan; do
    why="$(step_missing "$step")"
    if [[ -n "$why" ]]; then
      echo "prepush: $step skipped ($why)"
      continue
    fi
    run_step "$step" || { rc=$?; break; }
  done
  printf '%s' "$TIMINGS" | slowest_summary
  if [[ "$rc" == 0 ]]; then
    timing_line all ok $(($(now_ms) - start))
  fi
  return "$rc"
}

main() {
  local mode=normal plan_only=0 arg plan
  for arg in "$@"; do
    case "$arg" in
      --quick | --all)
        [[ "$mode" == normal ]] || { echo "prepush: --quick and --all exclude each other" >&2; return 2; }
        mode="${arg#--}" ;;
      --plan) plan_only=1 ;;
      -h | --help) sed -n '2,14p' "$0" | sed 's/^# \{0,1\}//'; return 0 ;;
      *) echo "prepush: unknown argument: $arg (try --help)" >&2; return 2 ;;
    esac
  done
  cd "$(git rev-parse --show-toplevel)"
  # A push from a linked worktree runs this hook with GIT_DIR set. Left in place, the tests' `git
  # init`, `commit` and `tag` in scratch directories would write to this repository instead.
  # shellcheck disable=SC2046 # a list of variable names
  unset $(git rev-parse --local-env-vars)
  plan="$(changed_files | plan_steps "$mode")"
  if [[ "$plan_only" == 1 ]]; then
    [[ -n "$plan" ]] && echo "$plan"
    return 0
  fi
  run_plan "$plan"
}

# Sourced by scripts/prepush.test.sh for its functions; run directly, it checks.
if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  main "$@"
fi

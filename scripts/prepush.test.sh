#!/usr/bin/env bash
# Tests for scripts/prepush.sh: which steps a change plans, the timing lines, and the runner's
# stop-at-first-failure and rerun output. No cargo, no network: steps are stubbed.
# Run: bash scripts/prepush.test.sh (scripts/lint.sh runs it, so CI's `scripts` job does).
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=scripts/prepush.sh
source "$here/prepush.sh"

failures=0
fail() {
  echo "FAIL: $*" >&2
  failures=$((failures + 1))
}

# plan MODE paths... -> the planned steps on one line.
plan() {
  local mode="$1"
  shift
  printf '%s\n' "$@" | plan_steps "$mode" | tr '\n' ' ' | sed 's/ $//'
}

expect_plan() {
  local want="$1" got
  shift
  got="$(plan "$@")"
  [[ "$got" == "$want" ]] || fail "plan $*: want [$want], got [$got]"
}

# Prose plans nothing, or the tests when a test reads the file.
expect_plan "" normal ""
expect_plan "" normal docs/logo.svg
expect_plan "" normal docs/guide.md changelog.d/x.fixed.md
expect_plan "test" normal README.md
expect_plan "test" normal docs/benchmarks.md
expect_plan "test" normal .github/workflows/release.yml
expect_plan "test" normal CONTRIBUTING.md
expect_plan "test" normal .github/workflows/web.yml # strip:web

# A Rust change outside the DTO crates: fmt, both clippy passes, tests; no deny, types, web.
expect_plan "fmt unsafe shear clippy clippy-all-features doc test" normal crates/mek-tls/src/lib.rs
expect_plan "fmt unsafe shear clippy clippy-all-features doc test" normal apps/mek/src/cmd/serve.rs

# The ts-rs DTO crates also check web/src/api/gen for drift. # strip:web
expect_plan "fmt unsafe shear clippy clippy-all-features doc types test" normal crates/mek-server/src/api.rs # strip:web

# Dependency changes add the dependency policy.
expect_plan "fmt unsafe deny shear clippy clippy-all-features doc types test" normal Cargo.lock # strip:web
expect_plan "fmt unsafe deny shear clippy clippy-all-features doc test" normal crates/mek-tls/Cargo.toml
# A DTO crate's manifest plans both deny and the ts-rs drift check. # strip:web
expect_plan "fmt unsafe deny shear clippy clippy-all-features doc types test" normal crates/mek-server/Cargo.toml # strip:web
expect_plan "fmt unsafe deny shear clippy clippy-all-features doc types test" normal crates/mek-core/Cargo.toml # strip:web
expect_plan "fmt unsafe deny shear clippy clippy-all-features doc types test" normal crates/mek-tokens/Cargo.toml # strip:web
expect_plan "deny shear test" normal deny.toml

# Web and desktop only run their own steps.
expect_plan "web" normal web/src/routes/index.tsx # strip:web
expect_plan "fmt-desktop unsafe test desktop-clippy desktop-test" normal desktop/src/view.rs # strip:desktop

# The unsafe-boundary list (AGENTS.md) and its checker plan the unsafe check.
expect_plan "unsafe test" normal AGENTS.md
expect_plan "unsafe test" normal scripts/check-unsafe.sh

# The gate tests itself when it changes.
expect_plan "script-tests test" normal scripts/prepush.sh
expect_plan "script-tests test" normal .githooks/pre-push

# --quick: fmt, host clippy, tests, and still only what the change affects.
expect_plan "fmt clippy test" quick crates/mek-tls/src/lib.rs Cargo.lock
expect_plan "" quick docs/guide.md
expect_plan "test" quick README.md

# --all, or no merge-base ("*"): everything, whatever changed.
expect_plan "$ALL_STEPS" all README.md
expect_plan "$ALL_STEPS" normal "*"
expect_plan "$QUICK_STEPS" quick "*"

# Every planned step has a command.
for step in $ALL_STEPS; do
  step_cmd "$step" >/dev/null || fail "no command for $step"
done

# Timing formatting.
[[ "$(fmt_ms 0)" == "0.0s" ]] || fail "fmt_ms 0: $(fmt_ms 0)"
[[ "$(fmt_ms 1234)" == "1.2s" ]] || fail "fmt_ms 1234: $(fmt_ms 1234)"
[[ "$(fmt_ms 59999)" == "59.9s" ]] || fail "fmt_ms 59999: $(fmt_ms 59999)"
[[ "$(fmt_ms 125000)" == "2m05s" ]] || fail "fmt_ms 125000: $(fmt_ms 125000)"
[[ "$(timing_line clippy ok 12300)" == "prepush: clippy ok 12.3s" ]] || fail "timing_line: $(timing_line clippy ok 12300)"
got="$(printf '400 fmt\n41200 test\n12000 clippy\n100 deny\n' | slowest_summary)"
[[ "$got" == "prepush: slowest: test 41.2s, clippy 12.0s, fmt 0.4s" ]] || fail "slowest_summary: $got"
[[ -z "$(printf '' | slowest_summary)" ]] || fail "slowest_summary of nothing printed a line"

# The runner, with stubbed steps: start lines before each step, stop at the first failure,
# print the failing step's output and its rerun command.
step_cmd() {
  case "$1" in
    one) echo "echo hidden-on-success" ;;
    two) echo "echo boom-output; exit 3" ;;
    three) echo "echo should-not-run" ;;
  esac
}
step_missing() { return 0; }
rc=0
out="$(run_plan "one two three")" || rc=$?
[[ "$rc" == 3 ]] || fail "run_plan exit: want 3, got $rc"
grep -q '^prepush: one \.\.\. start$' <<<"$out" || fail "no start line for one: $out"
grep -q '^prepush: one ok [0-9.]*s$' <<<"$out" || fail "no ok line for one: $out"
grep -q 'hidden-on-success' <<<"$out" && fail "a passing step's output was printed: $out"
grep -q '^boom-output$' <<<"$out" || fail "failing output not printed: $out"
grep -q '^prepush: two FAILED [0-9.]*s$' <<<"$out" || fail "no FAILED line: $out"
grep -q '^rerun: echo boom-output; exit 3$' <<<"$out" || fail "no rerun line: $out"
grep -q 'three' <<<"$out" && fail "ran a step after the failure: $out"
grep -q '^prepush: slowest: ' <<<"$out" || fail "no slowest summary: $out"

# A missing tool skips its step instead of failing the gate.
step_missing() { [[ "$1" == one ]] && echo "tool not installed"; return 0; }
out="$(run_plan "one")" || fail "a skipped step failed the gate"
grep -q '^prepush: one skipped (tool not installed)$' <<<"$out" || fail "no skip line: $out"

# End to end: a change no step covers exits at once with nothing run.
out="$(PREPUSH_CHANGED=docs/logo.svg bash "$here/prepush.sh")" || fail "nothing-to-check run failed"
[[ "$out" == "prepush: nothing to check (no file this gate covers changed)" ]] || fail "nothing-to-check output: $out"
out="$(PREPUSH_CHANGED=crates/mek-core/src/lib.rs bash "$here/prepush.sh" --quick --plan | tr '\n' ' ')"
[[ "$out" == "fmt clippy test " ]] || fail "--quick --plan: $out"
rc=0
bash "$here/prepush.sh" --quick --all >/dev/null 2>&1 || rc=$?
[[ "$rc" == 2 ]] || fail "--quick --all: want exit 2, got $rc"

# The steps never see the hook's GIT_DIR: their tests run git in scratch repositories.
out="$(
  run_plan() { echo "GIT_DIR=${GIT_DIR-unset}"; }
  GIT_DIR="$(git rev-parse --absolute-git-dir)"
  export GIT_DIR
  main --quick
)" || fail "main with GIT_DIR set failed"
[[ "$out" == "GIT_DIR=unset" ]] || fail "the hook's git environment reached the steps: $out"

if ((failures > 0)); then
  echo "prepush.test: $failures failure(s)" >&2
  exit 1
fi
echo "prepush.test: ok"

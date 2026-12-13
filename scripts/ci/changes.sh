#!/usr/bin/env bash
# Which parts of CI a change needs, decided inside each job as its first step (not in a separate
# `changes` job: `needs:` would put a whole job in front of `test`, the critical path). A job that
# skips its steps still reports success, so required checks stay green.
#
#   EVENT=pull_request scripts/ci/changes.sh   # PR checkout (fetch-depth: 2): diffs HEAD^1..HEAD
#   scripts/ci/changes.sh --stdin < paths      # classify a list of paths (tests)
#
# Prints and appends to $GITHUB_OUTPUT:
#   rust=true|false   the Rust jobs' steps
#   tla=true|false    TLC on the TLA+ safety configs (docs/verification.md)
#   loom=true|false   the loom model tests
#   kani=<crates>     the crates whose Kani harnesses to run (space-separated; empty: none)
# Anything but a pull request (push to main, merge queue, dispatch, schedule) runs everything.
# Kani is the exception, because installing it takes over a minute. A PR and the merge queue never run
# it. A push to main runs it for the crates its last commit changed; the nightly Properties workflow
# runs every harness, which covers the commits a coalesced run skipped. A dispatch runs every harness,
# so a red one can be bisected, and checked on a branch before it merges.
set -euo pipefail
cd "$(dirname "$0")/../.."

# A path that can't affect the Rust jobs (lint, test, coverage, build). Everything else can: when
# unsure, a path is Rust. Tests read README.md, CONTRIBUTING.md, docs/benchmarks.md, every
# Cargo.toml (e2e's license test) and the web workflows' BUN_VERSION (`mek-classify audit` lists
# what tests read; crates/mek-classify/src/rules.rs has the same rules).
# The web UI has its own workflow and web/dist isn't committed. # strip:web
not_rust() {
  case "$1" in
    docs/benchmarks.md | README.md | AGENTS.md | CONTRIBUTING.md) return 1 ;;
    Cargo.toml | */Cargo.toml) return 1 ;;
    docs/* | .claude/* | .github/ISSUE_TEMPLATE/* | changelog.d/*) return 0 ;;
    web/*) return 0 ;; # strip:web
    .github/workflows/desktop.yml) return 0 ;; # strip:desktop
    .github/workflows/miri.yml) return 0 ;; # strip:boundary-example
    .github/workflows/strip.yml) return 0 ;;
    .github/workflows/ci-tick.yml | .github/workflows/app-broker.yml) return 0 ;;
    .github/workflows/interaction-limits.yml | .github/dependabot.yml | .github/CODEOWNERS) return 0 ;;
    .github/workflows/changelog.yml | .github/workflows/hosts.yml) return 0 ;;
    fuzz/* | .github/workflows/fuzz.yml) return 0 ;; # strip:fuzz
    .bazel* | buildbuddy.yaml | bazel/*) return 0 ;; # strip:bazel
    scripts/template/* | .github/workflows/template.yml) return 0 ;;
    scripts/repo/*) return 0 ;;
    .github/labels.tsv | .github/home-repository) return 0 ;;
    _typos.toml | .shellcheckrc | .editorconfig) return 0 ;;
    .github/*.md | LICENSE* | *.md) [[ "$1" != */* || "$1" == .github/* ]] ;;
    *) return 1 ;;
  esac
}

# The formal checks run only when their own files change (docs/verification.md): a spec or its
# configs for TLC, a file with `cfg(loom)` tests (dependency-free by rule) for loom, any source of
# a crate with `cfg(kani)` harnesses for that crate's Kani. Their runner and the CI wiring rerun
# the cheap two; dependency bumps rerun loom.
# Every crate with Kani harnesses: what a change to the tool or its runner must re-check.
kani_crates() {
  local dir
  for dir in crates/*/src apps/*/src; do
    if grep -rqsE 'cfg\(.*\bkani\b' "$dir"; then dir=${dir%/src}; echo "kani:${dir##*/}"; fi
  done
}

formal() {
  case "$1" in
    scripts/verify.sh | .github/workflows/ci.yml | ci/tools.txt) echo tla loom; kani_crates ;;
    docs/verification/* | ci/tools.sha256) echo tla ;;
    Cargo.toml | Cargo.lock) echo loom ;;
  esac
  if [[ "$1" == *.rs ]] && grep -qsE 'cfg\(.*\bloom\b' "$1"; then echo loom; fi
  # The loom dev-dependency, not the workspace-wide `check-cfg` line a crate may repeat.
  if [[ "$1" == */Cargo.toml ]] && grep -qsE "^\[target\.'cfg\(loom\)'\.dev-dependencies\]" "$1"; then echo loom; fi
  if [[ "$1" =~ ^(crates|apps)/([^/]+)/src/ ]] && grep -rqsE 'cfg\(.*\bkani\b' "${1%%/src/*}/src"; then
    echo "kani:${BASH_REMATCH[2]}"
  fi
  return 0
}

classify() {
  local rust=false tla=false loom=false kani="" path f
  while IFS= read -r path; do
    [[ -n "$path" ]] || continue
    if ! not_rust "$path"; then rust=true; fi
    for f in $(formal "$path"); do
      case "$f" in
        tla) tla=true ;;
        loom) loom=true ;;
        kani:*) [[ " $kani " == *" ${f#kani:} "* ]] || kani="${kani:+$kani }${f#kani:}" ;;
      esac
    done
  done
  printf 'rust=%s\ntla=%s\nloom=%s\nkani=%s\n' "$rust" "$tla" "$loom" "$kani"
}

if [[ "${1:-}" == --stdin ]]; then
  classify
  exit
fi

# --no-renames: a rename is listed at its old path too. Without it, code moved to docs/ looks like a
# change to docs/ alone, and the Rust jobs skip.
changed() { git -c core.quotePath=false diff --name-only --no-renames HEAD^1 HEAD; }

if [[ "${EVENT:-}" == pull_request ]]; then
  # A PR checkout is the merge commit; its first parent is the base branch tip.
  out=$(changed | classify | sed 's/^kani=.*/kani=/')
else
  case "${EVENT:-}" in
    push)
      # A new repository's first commit has no parent: everything in it is new.
      if git rev-parse -q --verify HEAD^1 >/dev/null; then
        paths=$(changed)
      else
        paths=$(git ls-files)
      fi
      kani=$(classify <<<"$paths" | sed -n 's/^kani=//p')
      ;;
    *_dispatch) kani=$(kani_crates | sed 's/^kani://' | paste -sd' ' -) ;;
    *) kani= ;;
  esac
  out=$(printf 'rust=true\ntla=true\nloom=true\nkani=%s\n' "$kani")
fi
echo "$out"
[[ -z "${GITHUB_OUTPUT:-}" ]] || echo "$out" >>"$GITHUB_OUTPUT"

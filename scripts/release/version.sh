#!/usr/bin/env bash
# version.sh: what this release.yml run does, as key=value lines for $GITHUB_OUTPUT. Run from
# the checkout (tags fetched). Env: EVENT, REF_TYPE, REF_NAME (github.*), BEFORE (push only: the
# commit main was at before the push), HEAD_REF and BASE (pull_request only: the PR's branch and
# the base commit it is diffed against).
#   mode=release  a vX.Y.Z tag push matching the workspace version, or a push to main that
#                 changed workspace.package.version to one with no tag yet (a merged release PR)
#   mode=skip     a push to main that left the version alone, or whose version is already tagged
#   mode=dry-run  workflow_dispatch, a release PR (branch release/*), and a PR that edits the
#                 release build: build and smoke, publish nothing
#   mode=skip     also any other PR (one that only touched Cargo.toml)
# Exits 1 (no mode) on a tag that doesn't match the version.
# Also on a desktop version that differs. # strip:desktop
set -euo pipefail
ws_version() { python3 -c 'import sys, tomllib; print(tomllib.loads(sys.stdin.read())["workspace"]["package"]["version"])'; }
version=$(ws_version < Cargo.toml)
# strip:desktop begin
if [[ -f desktop/Cargo.toml ]]; then
  desktop=$(python3 -c 'import tomllib; print(tomllib.load(open("desktop/Cargo.toml","rb"))["package"]["version"])')
  if [[ "$desktop" != "$version" ]]; then
    echo "::error::desktop/Cargo.toml version $desktop != workspace.package.version $version (run scripts/release/set-version.sh)" >&2
    exit 1
  fi
fi
# strip:desktop end
tag="v$version"
sha=$(git rev-parse HEAD)
event="${EVENT:-}" ref_type="${REF_TYPE:-}" ref_name="${REF_NAME:-}"
why=""
if [[ "$event" == push && "$ref_type" == tag ]]; then
  if [[ ! "$ref_name" =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z][0-9A-Za-z.-]*)?$ ]]; then
    echo "::error::tag must be vX.Y.Z or vX.Y.Z-<pre>, got $ref_name" >&2; exit 1
  fi
  if [[ "$ref_name" != "$tag" ]]; then
    echo "::error::tag $ref_name does not match workspace.package.version $version" >&2; exit 1
  fi
  mode=release why="tag $tag pushed"
elif [[ "$event" == push ]]; then
  # The version main had before this push; unknown (first push, history rewritten) counts as changed.
  before=""
  if [[ -n "${BEFORE:-}" && ! "$BEFORE" =~ ^0+$ ]]; then
    before=$(git show "$BEFORE:Cargo.toml" 2>/dev/null | ws_version 2>/dev/null || true)
  fi
  if [[ "$before" == "$version" ]]; then
    mode=skip why="workspace.package.version is still $version"
  elif git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
    mode=skip why="$tag already exists"
  else
    mode=release why="version ${before:-?} -> $version, no $tag yet"
  fi
elif [[ "$event" == pull_request ]]; then
  # The release PR runs the whole build before it is merged; other Cargo.toml PRs end here.
  changed="?"
  if [[ -n "${BASE:-}" ]] && files=$(git diff --name-only "$BASE" HEAD 2>/dev/null); then changed=$files; fi
  if [[ "${HEAD_REF:-}" == release/* ]]; then
    mode=dry-run why="release PR (a release/ branch)"
  elif [[ "$changed" == "?" ]]; then
    mode=dry-run why="pull_request (changed files unknown)"
  elif grep -qE '^(\.github/workflows/release\.yml|scripts/release/|ci/Dockerfile$|\.dockerignore$)' <<<"$changed"; then
    mode=dry-run why="PR edits the release build"
  else
    mode=skip why="PR doesn't touch the release build"
  fi
else
  mode=dry-run why="$event"
fi
if [[ "$mode" == release ]]; then
  publish=true label="$version" retention=7
else
  publish=false retention=14
  label="${version}-dev.$(date -u +%Y%m%d).${sha:0:7}"
fi
prerelease=false
[[ "$version" == *-* ]] && prerelease=true
cat <<OUT
mode=$mode
why=$why
version=$version
label=$label
tag=$tag
sha=$sha
epoch=$(git log -1 --format=%ct)
publish=$publish
prerelease=$prerelease
retention=$retention
OUT

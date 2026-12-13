#!/usr/bin/env bash
# Keep a persistent target dir (one kept between jobs, as on a self-hosted runner) under a size cap
# without emptying it: first drop what this job didn't touch, and wipe everything only if that
# wasn't enough. Removing `incremental/` state keeps cargo's fingerprints, so the next build
# recompiles only what changed, not every dependency. docs/ci.md, "A persistent target dir".
#
#   scripts/ci/target-cap.sh stamp           at job setup: mark the time this job started
#   scripts/ci/target-cap.sh enforce <cap>   at job end: get under <cap> (e.g. 60G, 512M, 4096K)
#   scripts/ci/target-cap.sh stale-triples   print the target/<triple> dirs untouched since the stamp
#
# The target dir is CARGO_TARGET_DIR, else `target` at the repository root. Nothing is removed
# through a symlink, outside the target dir, or from a dir cargo didn't make (no CACHEDIR.TAG).
set -uo pipefail

say() { echo "target-cap: $*" >&2; }
usage() { echo "usage: target-cap.sh stamp | enforce <cap: N[K|M|G]> | stale-triples" >&2; exit 2; }

root=$(git rev-parse --show-toplevel 2>/dev/null || pwd)
target=${CARGO_TARGET_DIR:-$root/target}
[[ "$target" == /* ]] || target=$PWD/$target
target=${target%/}
stamp=$target/.target-cap-stamp

# The target dir is safe to remove from: a real directory, made by cargo, not / or $HOME.
guarded() {
  if [[ -z "$target" || -L "$target" || ! -d "$target" ]]; then
    say "not touching $target: not a directory, or a symlink"
    return 1
  fi
  if [[ "$target" == / || "$target" == "${HOME:-/}" || ! -f "$target/CACHEDIR.TAG" ]]; then
    say "not touching $target: not a cargo target dir (no CACHEDIR.TAG)"
    return 1
  fi
}

# Removes each path, if it lies strictly inside the target dir.
remove() {
  local p
  for p in "$@"; do
    [[ -e "$p" || -L "$p" ]] || continue
    case "$p" in
      "$target"/*) ;;
      *) say "not removing $p: outside $target"; continue ;;
    esac
    [[ "$p" != *..* ]] || { say "not removing $p: has .."; continue; }
    rm -rf -- "$p"
  done
}

kb() { du -sk "$target" 2>/dev/null | cut -f1; }

# A size, N with an optional K, M or G suffix (powers of 1024), in KiB.
cap_kb() {
  local n unit
  [[ "$1" =~ ^([0-9]{1,9})([KkMmGg]?)$ ]] || return 1
  n=$((10#${BASH_REMATCH[1]}))
  unit=${BASH_REMATCH[2]^^}
  case "$unit" in
    G) echo $((n * 1024 * 1024)) ;;
    M) echo $((n * 1024)) ;;
    *) echo "$n" ;;
  esac
}

# Each crate's incremental dir (target/[<triple>/]<profile>/incremental/<crate>-<hash>) not
# modified since the stamp. rustc starts a new session dir in it each time it compiles the crate,
# so an untouched one belongs to a crate this job didn't compile.
untouched_incremental() {
  local inc
  while read -r inc; do
    find "$inc" -mindepth 1 -maxdepth 1 -type d ! -newer "$stamp" -print 2>/dev/null
  done < <(find "$target" -mindepth 2 -maxdepth 3 -type d -name incremental -prune -print 2>/dev/null)
}

# target/<triple> dirs (a child holds a profile's `.fingerprint`; a host profile dir holds its own)
# with nothing in them modified since the stamp: a cross target this job didn't build.
stale_triples() {
  local d
  [[ -f "$stamp" ]] || return 0
  for d in "$target"/*/; do
    d=${d%/}
    [[ -d "$d" && ! -L "$d" && ! -e "$d/.fingerprint" ]] || continue
    compgen -G "$d/*/.fingerprint" >/dev/null || continue
    [[ -z $(find "$d" -newer "$stamp" -print -quit 2>/dev/null) ]] && echo "$d"
  done
}

# Prints "<freed KiB> <what>" and removes the paths, if any.
prune() {
  local what=$1 before after
  shift
  (($# > 0)) || return 0
  before=$(kb)
  remove "$@"
  after=$(kb)
  say "removed $# $what: freed $(((before - after) / 1024)) MiB"
}

enforce() {
  local cap size ds
  cap=$(cap_kb "${1:-}") || usage
  guarded || return 0
  size=$(kb)
  if ((size <= cap)); then
    say "$((size / 1024)) MiB, under the cap of $((cap / 1024)) MiB"
    return 0
  fi
  say "$((size / 1024)) MiB, over the cap of $((cap / 1024)) MiB"
  if [[ -f "$stamp" ]]; then
    mapfile -t ds < <(untouched_incremental)
    prune "incremental dirs this job didn't touch" "${ds[@]}"
    size=$(kb)
    if ((size > cap)); then
      mapfile -t ds < <(stale_triples)
      prune "target triples this job didn't build" "${ds[@]}"
      size=$(kb)
    fi
  else
    say "no stamp from this job's setup (target-cap.sh stamp): can't tell what it touched"
  fi
  if ((size <= cap)); then
    say "$((size / 1024)) MiB, under the cap"
    return 0
  fi
  say "still $((size / 1024)) MiB: emptying $target"
  mapfile -t ds < <(find "$target" -mindepth 1 -maxdepth 1 ! -name CACHEDIR.TAG 2>/dev/null)
  remove "${ds[@]}"
}

case "${1:-}" in
  stamp)
    [[ ! -L "$target" ]] || { say "not stamping $target: a symlink"; exit 0; }
    mkdir -p "$target" && touch "$stamp"
    ;;
  enforce) enforce "${2:-}" ;;
  stale-triples) [[ -L "$target" || ! -d "$target" ]] || stale_triples ;;
  *) usage ;;
esac

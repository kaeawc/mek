#!/usr/bin/env bash
# Installs Debian packages on a throwaway CI VM, fast: every workflow's apt step goes through here.
#
#   scripts/ci/apt-install.sh libxkbcommon-dev libwayland-dev
#
# No recommends, no fsync per file (the VM is discarded), no pty, no prompts, no needrestart, and
# no man-db index rebuild after the install (its trigger is most of a small install's time). Prints
# how long it took so the cost stays visible in the log. Exit status is apt-get's.
set -euo pipefail

(($#)) || { echo "usage: apt-install.sh <package>..." >&2; exit 2; }
start=$SECONDS

sudo=(sudo)
[[ $(id -u) -eq 0 ]] && sudo=()
env=(env DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1)
opts=(-qq -o Dpkg::Use-Pty=0 -o Dpkg::Options::=--force-unsafe-io -o Acquire::Retries=3)

# man-db rebuilds its whole index after every install while this file exists.
"${sudo[@]}" rm -f "${MAN_DB_AUTO_UPDATE:-/var/lib/man-db/auto-update}"
"${sudo[@]}" "${env[@]}" apt-get "${opts[@]}" update
"${sudo[@]}" "${env[@]}" apt-get "${opts[@]}" install -y --no-install-recommends "$@"

echo "apt-install: $* in $((SECONDS - start)) s"

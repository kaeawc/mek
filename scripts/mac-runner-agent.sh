#!/usr/bin/env bash
# Keeps a Mac's mek runner running (docs/runners.md): a launchd agent in your login session that starts
# `mek runner run` at login and again whenever it exits, logging to ~/Library/Logs/mek-runner.log.
# It runs as you, so it reads the runner's token from your Keychain as a terminal would.
# Usage: scripts/mac-runner-agent.sh NAME OWNER/REPO [OWNER/REPO...]   install or update, and start
#        scripts/mac-runner-agent.sh --remove                          stop and remove
set -euo pipefail

label=dev.mek.runner
plist="$HOME/Library/LaunchAgents/$label.plist"
log="$HOME/Library/Logs/mek-runner.log"
mek=/usr/local/bin/mek
domain="gui/$(id -u)"

[[ $(uname -s) == Darwin ]] || {
  echo "a Mac runner's agent is for macOS" >&2
  exit 1
}

if [[ ${1:-} == --remove ]]; then
  launchctl bootout "$domain/$label" 2>/dev/null || true
  rm -f "$plist"
  echo "removed $label"
  exit 0
fi

(($# >= 2)) || {
  echo "usage: $0 NAME OWNER/REPO [OWNER/REPO...] | --remove" >&2
  exit 2
}
name=$1
shift
[[ $name =~ ^[a-z0-9-]{1,63}$ ]] || {
  echo "a runner's name is a-z, 0-9 and -" >&2
  exit 2
}
[[ -x $mek ]] || {
  echo "install mek at $mek first (docs/runners.md)" >&2
  exit 1
}

args=("$mek" runner run --name "$name" --user-prefix _mekjob --root /var/mek)
for repo in "$@"; do
  [[ $repo =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]] || {
    echo "$repo isn't OWNER/NAME" >&2
    exit 2
  }
  args+=(--repo "$repo")
done

mkdir -p "$(dirname "$plist")" "$(dirname "$log")"
{
  echo '<?xml version="1.0" encoding="UTF-8"?>'
  echo '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">'
  echo '<plist version="1.0"><dict>'
  echo "  <key>Label</key><string>$label</string>"
  echo '  <key>ProgramArguments</key><array>'
  for a in "${args[@]}"; do echo "    <string>$a</string>"; done
  echo '  </array>'
  # PATH for sudo and the job's tools; the job's own toolchain comes from its slot's cache.
  echo '  <key>EnvironmentVariables</key><dict><key>PATH</key><string>/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin</string></dict>'
  echo '  <key>RunAtLoad</key><true/>'
  echo '  <key>KeepAlive</key><true/>'
  # Not faster than every 10 s when it keeps failing (no network, a bad token).
  echo '  <key>ThrottleInterval</key><integer>10</integer>'
  echo '  <key>ProcessType</key><string>Background</string>'
  echo "  <key>StandardOutPath</key><string>$log</string>"
  echo "  <key>StandardErrorPath</key><string>$log</string>"
  echo '</dict></plist>'
} >"$plist"
plutil -lint "$plist" >/dev/null

launchctl bootout "$domain/$label" 2>/dev/null || true
launchctl bootstrap "$domain" "$plist"
echo "started $label; its log: $log"

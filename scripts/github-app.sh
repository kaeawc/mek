#!/usr/bin/env bash
# Creates mek's GitHub App and gives its secrets to Fly, without showing or saving one
# (docs/hosting.md, "The first check").
#
#   scripts/github-app.sh [fly-app]    default: mek
#
# GitHub hands the secrets out once, for a code that is in the address the browser ends at. So Fly is
# checked first, only an address with a code in it is used, and Fly is asked again if it fails.
set -euo pipefail
cd "$(dirname "$0")/.."

app=${1:-mek}
fly status --app "$app" >/dev/null || { echo "fly can't reach the app $app: see the error above" >&2; exit 1; }
gh auth status >/dev/null 2>&1 || { echo "gh is not signed in: gh auth login" >&2; exit 1; }

browser=$(command -v open || command -v xdg-open || true)
if [[ -z "$browser" ]] || ! "$browser" ci/github-app.html; then
  echo "Open ci/github-app.html in your browser."
fi
echo "Press the button there and create the App. The browser then goes to an address on localhost that"
echo "doesn't load. Copy the whole address."

code=
while [[ -z "$code" ]]; do
  read -rsp "Paste it here and press Enter (it isn't shown): " address || { echo; echo "nothing was sent" >&2; exit 1; }
  echo
  code=$(printf '%s\n' "$address" | sed -nE 's#^http://localhost/mek-app-created\?([^ ]*&)?code=([A-Za-z0-9_-]{20,100})(&[^ ]*)?$#\2#p')
  [[ -n "$code" ]] || echo "That isn't the address: it starts with http://localhost/mek-app-created?code=. Nothing was sent."
done

# In a variable, never in a file or an argument. The key has line breaks, so it goes in base64.
settings=$(gh api -X POST "app-manifests/$code/conversions" --jq \
  '"MEK_GITHUB_APP_ID=\(.id)", "MEK_GITHUB_WEBHOOK_SECRET=\(.webhook_secret)", "MEK_GITHUB_APP_KEY=\(.pem | @base64)"') || {
  echo "GitHub didn't give the secrets. A code works once, within an hour: delete the App and run this again." >&2
  exit 1
}
until printf '%s\n' "$settings" | fly secrets import --app "$app"; do
  read -rp "Fly didn't take them. Press Enter to try again, or Ctrl-C to give up: " || exit 1
done
echo "Done. Now install the App: https://github.com/settings/apps"

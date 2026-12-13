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
# When the network fails, gh's error has the address it asked, with the code, which then still works.
convert() {
  { gh api -X POST "app-manifests/$code/conversions" --jq \
    '"MEK_GITHUB_APP_ID=\(.id)", "MEK_GITHUB_WEBHOOK_SECRET=\(.webhook_secret)", "MEK_GITHUB_APP_KEY=\(.pem | @base64)"' \
    2>&1 >&3 | sed "s/$code/CODE/g" >&2; } 3>&1
}
until settings=$(convert); do
  echo "GitHub didn't give the secrets. A code works once, within an hour. If the network failed, press Enter to try" >&2
  read -rp "again. If GitHub answered, press Ctrl-C, delete the App and run this again: " || exit 1
done
until printf '%s\n' "$settings" | fly secrets import --app "$app"; do
  read -rp "Fly didn't take them. Press Enter to try again, or Ctrl-C to give up: " || exit 1
done

# mek starts without the App when a setting is wrong, so ask it: with the App, a request without a signature is
# a 401; without it, the address is a 404.
url="https://$app.fly.dev/github/webhook"
for _ in {1..20}; do
  status=$(curl -s -o /dev/null -w '%{http_code}' --max-time 10 -X POST "$url") || true
  [[ "$status" != 401 ]] || { echo "mek has the App. Now install it: https://github.com/organizations/tinkworks/settings/apps"; exit 0; }
  sleep 3
done
echo "Fly has the secrets, but $url answers ${status:-nothing}, not 401. The reason is in the log, at" >&2
echo "\"the GitHub App is off\": fly logs --app $app --no-tail" >&2
exit 1

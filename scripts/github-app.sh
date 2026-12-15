#!/usr/bin/env bash
# Creates mek's GitHub App and gives its secrets to Fly, without showing or saving one
# (docs/hosting.md, "The first check"). Every install-specific name is a setting, read from the
# environment with tinkworks' values as the defaults; the first argument overrides the Fly app:
#
#   scripts/github-app.sh [fly-app]
#
#   FLY_APP=mek                       the Fly app (default: mek)
#   MEK_GITHUB_ORGANIZATION=tinkworks the GitHub organization
#   MEK_GITHUB_REPOSITORY=tinkworks/mek  the repository, org/name
#   MEK_GITHUB_APP_NAME=mek-$MEK_GITHUB_ORGANIZATION  the App's display name
#
# GitHub hands the secrets out once, for a code that is in the address the browser ends at. So Fly is
# checked first, only an address with a code in it is used, and Fly is asked again if it fails.
set -euo pipefail
cd "$(dirname "$0")/.."

app=${1:-${FLY_APP:-mek}}
org=${MEK_GITHUB_ORGANIZATION:-tinkworks}
repo=${MEK_GITHUB_REPOSITORY:-tinkworks/mek}
app_name=${MEK_GITHUB_APP_NAME:-mek-$org}
url="https://$app.fly.dev"

fly status --app "$app" >/dev/null || { echo "fly can't reach the app $app: see the error above" >&2; exit 1; }
gh auth status >/dev/null 2>&1 || { echo "gh is not signed in: gh auth login" >&2; exit 1; }

# The manifest form is rendered from ci/github-app.html into a scratch file, never the repository:
# the browser must open a copy with the placeholders substituted, and it holds no secret.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
sed -e "s|{{APP_NAME}}|$app_name|g" \
    -e "s|{{ORGANIZATION}}|$org|g" \
    -e "s|{{REPOSITORY}}|$repo|g" \
    -e "s|{{URL}}|$url|g" \
    ci/github-app.html >"$tmp/github-app.html"

browser=$(command -v open || command -v xdg-open || true)
if [[ -z "$browser" ]] || ! "$browser" "$tmp/github-app.html"; then
  echo "Open $tmp/github-app.html in your browser."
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
for _ in {1..20}; do
  status=$(curl -s -o /dev/null -w '%{http_code}' --max-time 10 -X POST "$url/github/webhook") || true
  [[ "$status" != 401 ]] || { echo "mek has the App. Now install it: https://github.com/organizations/$org/settings/apps"; exit 0; }
  sleep 3
done
echo "Fly has the secrets, but $url/github/webhook answers ${status:-nothing}, not 401. The reason is in the log, at" >&2
echo "\"the GitHub App is off\": fly logs --app $app --no-tail" >&2
exit 1

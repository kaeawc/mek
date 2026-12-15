#!/usr/bin/env bash
# Tests for scripts/github-app.sh, with stand-ins for gh, fly and the browser.
set -euo pipefail
cd "$(dirname "$0")/.."

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/bin"
key=$'-----BEGIN RSA PRIVATE KEY-----\nc2VjcmV0LWtleQ==\n-----END RSA PRIVATE KEY-----\n'
jq -n --arg pem "$key" '{id: 42, slug: "x", webhook_secret: "the-webhook-secret", pem: $pem}' >"$tmp/answer.json"

# gh writes down its arguments, and answers through the filter it is given.
cat >"$tmp/bin/gh" <<EOF
#!/usr/bin/env bash
[[ "\$1" == auth ]] && exit 0
echo "\$*" >>"$tmp/gh.log"
[[ ! -e "$tmp/gh-fails" ]] || { echo '{"message":"a=b"}'; echo "gh: Not Found (HTTP 404)" >&2; exit 1; }
if [[ -e "$tmp/no-network" ]]; then
  rm "$tmp/no-network"
  echo "Post \"https://api.github.com/\$4\": dial tcp: no such host" >&2
  exit 1
fi
exec jq -r "\${@: -1}" "$tmp/answer.json"
EOF
# fly keeps what it is given, and fails as often as the file says.
cat >"$tmp/bin/fly" <<EOF
#!/usr/bin/env bash
echo "\$*" >>"$tmp/fly.log"
if [[ "\$1" == status ]]; then [[ ! -e "$tmp/no-app" ]]; exit; fi
cat >"$tmp/fly.in"
if [[ -e "$tmp/fly-fails" ]]; then rm "$tmp/fly-fails"; exit 1; fi
EOF
printf '#!/usr/bin/env bash\n' | tee "$tmp/bin/sleep" >"$tmp/bin/xdg-open"
# open records the rendered form it was given and copies it, before the script's trap removes it.
cat >"$tmp/bin/open" <<EOF
#!/usr/bin/env bash
echo "\$*" >>"$tmp/opened.log"
cp "\$1" "$tmp/rendered.html"
EOF
# mek, through curl: each answer once, then the last one again.
cat >"$tmp/bin/curl" <<EOF
#!/usr/bin/env bash
echo "\$*" >>"$tmp/curl.log"
head -n 1 "$tmp/mek"
[[ \$(wc -l <"$tmp/mek") -lt 2 ]] || sed -i.old 1d "$tmp/mek"
EOF
echo 401 >"$tmp/mek"
chmod +x "$tmp/bin/"*

# Runs the script with the lines as what the owner pastes; the output and exit code are in $out and $rc.
run() {
  rm -f "$tmp/curl.log" "$tmp/gh.log" "$tmp/fly.log" "$tmp/fly.in" "$tmp/opened.log" "$tmp/rendered.html"
  rc=0
  out=$(printf '%s\n' "$@" | PATH="$tmp/bin:$PATH" scripts/github-app.sh 2>&1) || rc=$?
}
fail() { echo "github-app.sh: $1: rc=$rc, output: $out" >&2; exit 1; }

code=a180b1a3d263c81bc6441d7b990bae27d4c10679
good="http://localhost/mek-app-created?code=$code"

# What isn't the address goes nowhere, and isn't repeated: the clipboard may hold a password.
wrong=("hunter2-my-password" "" "https://evil.example/?code=$code" "http://localhost/mek-app-created?code=short"
  "http://localhost/mek-app-created?code=$code/../../user" "prefix $good" "http://localhost/mek-app-created?code=$code and more")
run "${wrong[@]}"
[[ $rc -ne 0 && ! -e "$tmp/gh.log" && ! -e "$tmp/fly.in" ]] || fail "a wrong address was used"
[[ "$out" != *hunter2* && "$out" != *"$code"* ]] || fail "it showed what was pasted"

# After a wrong one, the right one still works.
for address in "$good" "$good&state=x" "http://localhost/mek-app-created?state=x&code=$code"; do
  run "hunter2-my-password" "$address"
  [[ $rc -eq 0 ]] || fail "$address"
  [[ $(cat "$tmp/gh.log") == "api -X POST app-manifests/$code/conversions --jq "* ]] || fail "asked GitHub: $(cat "$tmp/gh.log")"
  [[ $(sed 's/=.*//' "$tmp/fly.in" | tr '\n' ' ') == "MEK_GITHUB_APP_ID MEK_GITHUB_WEBHOOK_SECRET MEK_GITHUB_APP_KEY " ]] || fail "gave Fly"
  [[ $(sed -n 's/^MEK_GITHUB_APP_KEY=//p' "$tmp/fly.in" | jq -Rr '@base64d') == "${key%$'\n'}" ]] || fail "the key arrived changed"
  [[ "$out" != *the-webhook-secret* && "$out" != *BEGIN* && "$out" != *"$code"* ]] || fail "it showed a secret"
  ! grep -qE 'secret-|BEGIN|the-webhook' "$tmp/fly.log" || fail "a secret was an argument"
done

# Fly fails once: the secrets aren't lost.
touch "$tmp/fly-fails"
run "$good" ""
[[ $rc -eq 0 && $(grep -c secrets "$tmp/fly.log") -eq 2 && $(wc -l <"$tmp/gh.log") -eq 1 ]] || fail "Fly failed once"

# The network fails once: gh's error shows the code, which still works. It isn't shown, and isn't lost.
touch "$tmp/no-network"
run "$good" ""
[[ $rc -eq 0 && "$out" == *"app-manifests/CODE/conversions"*"no such host"* && "$out" != *"$code"* ]] || fail "no network"

# mek takes a moment to come back with the App.
printf '000\n404\n401\n' >"$tmp/mek"
run "$good"
[[ $rc -eq 0 && "$out" == *"mek has the App"* && $(wc -l <"$tmp/curl.log") -eq 3 ]] || fail "mek was slow"
[[ $(head -1 "$tmp/curl.log") == *"-X POST https://mek.fly.dev/github/webhook" ]] || fail "asked $(cat "$tmp/curl.log")"

# mek doesn't take the settings: that isn't done.
echo 404 >"$tmp/mek"
run "$good"
[[ $rc -ne 0 && "$out" != *"mek has the App"* && "$out" == *"answers 404, not 401"* ]] || fail "mek refused the settings"
echo 401 >"$tmp/mek"

# GitHub refuses: Fly gets nothing, not even the error.
touch "$tmp/gh-fails"
run "$good"
[[ $rc -ne 0 && ! -e "$tmp/fly.in" ]] || fail "GitHub refused"
rm "$tmp/gh-fails"

# Another hoster's names come from the environment: the rendered manifest and every message use
# them, and no tinkworks name is left in either.
rm -f "$tmp/opened.log" "$tmp/rendered.html" "$tmp/curl.log"
rc=0
out=$(printf '%s\n' "$good" | PATH="$tmp/bin:$PATH" FLY_APP=their-app MEK_GITHUB_ORGANIZATION=their-org \
  MEK_GITHUB_REPOSITORY=their-org/their-repo MEK_GITHUB_APP_NAME=their-app-name scripts/github-app.sh 2>&1) || rc=$?
[[ $rc -eq 0 ]] || fail "another hoster's names"
rendered=$(cat "$tmp/rendered.html")
for want in "organizations/their-org/settings/apps/new" "their-app-name" \
  "https://github.com/their-org/their-repo" "https://their-app.fly.dev/github/webhook"; do
  [[ "$rendered" == *"$want"* ]] || fail "rendered manifest lacks $want"
done
[[ "$rendered" != *tinkworks* && "$rendered" != *mek.fly.dev* ]] || fail "the manifest keeps a tinkworks name"
[[ "$out" == *"organizations/their-org/settings/apps"* ]] || fail "install URL uses the organization"
[[ "$out" != *tinkworks* && "$out" != *mek.fly.dev* ]] || fail "a message keeps a tinkworks name"
[[ $(head -1 "$tmp/curl.log") == *"-X POST https://their-app.fly.dev/github/webhook" ]] || fail "asked $(cat "$tmp/curl.log")"

# Without the Fly app nothing is started.
touch "$tmp/no-app"
run "$good"
[[ $rc -ne 0 && ! -e "$tmp/gh.log" ]] || fail "there is no app"
echo "github-app.sh: ok"

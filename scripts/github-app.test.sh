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
[[ ! -e "$tmp/gh-fails" ]] || { echo '{"message":"a=b"}'; exit 1; }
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
printf '#!/usr/bin/env bash\n' | tee "$tmp/bin/open" >"$tmp/bin/xdg-open"
chmod +x "$tmp/bin/"*

# Runs the script with the lines as what the owner pastes; the output and exit code are in $out and $rc.
run() {
  rm -f "$tmp/gh.log" "$tmp/fly.log" "$tmp/fly.in"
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

# GitHub refuses: Fly gets nothing, not even the error.
touch "$tmp/gh-fails"
run "$good"
[[ $rc -ne 0 && ! -e "$tmp/fly.in" ]] || fail "GitHub refused"
rm "$tmp/gh-fails"

# Without the Fly app nothing is started.
touch "$tmp/no-app"
run "$good"
[[ $rc -ne 0 && ! -e "$tmp/gh.log" ]] || fail "there is no app"
echo "github-app.sh: ok"

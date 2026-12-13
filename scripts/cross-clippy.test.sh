#!/usr/bin/env bash
# cross-clippy.sh with a fake `rustup` and `cargo`: --prefetch returns while the install is still
# going, and the next run waits for it and makes up for one that failed.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'touch "$tmp/go"; sleep 0.2; rm -rf "$tmp"' EXIT
no() { echo "FAIL: $*" >&2; exit 1; }
mkdir "$tmp/bin"
cat >"$tmp/bin/rustup" <<'EOF'
#!/usr/bin/env bash
# The first install waits for $FAKE/go; it fails if $FAKE/fail exists.
if [[ ! -e "$FAKE/first" ]]; then
  touch "$FAKE/first"
  while [[ -d "$FAKE" && ! -e "$FAKE/go" ]]; do sleep 0.05; done
fi
echo "rustup $*" >>"$FAKE/log"
[[ ! -e "$FAKE/fail" ]] || { rm "$FAKE/fail"; exit 1; }
EOF
cat >"$tmp/bin/cargo" <<'EOF'
#!/usr/bin/env bash
echo "cargo $* CC=${CC_x86_64_pc_windows_msvc##*/} AR=${AR_x86_64_pc_windows_msvc##*/}" >>"$FAKE/log"
EOF
chmod +x "$tmp/bin"/*
export FAKE=$tmp RUNNER_TEMP=$tmp PATH="$tmp/bin:$PATH"
cross() { "$here/cross-clippy.sh" "$@"; }
target=x86_64-pc-windows-msvc
want="cargo clippy --target $target --all-targets --locked -- -D warnings CC=stub-cc.sh AR=stub-cc.sh"

# Output captured: an install that kept the caller's stdout would hold this open.
touch "$tmp/fail"
[[ -z $(cross --prefetch aarch64-apple-darwin "$target") ]] || no "--prefetch printed something"
[[ ! -e "$tmp/log" ]] || no "--prefetch waited for the install"
cross "$target" --locked &
pid=$!
sleep 0.5
[[ ! -e "$tmp/log" ]] || no "ran before the install ended: $(cat "$tmp/log")"
touch "$tmp/go"
wait "$pid" || no "exit $?"
# The install failed, so the run did it again, then linted.
all="rustup target add aarch64-apple-darwin $target"
[[ $(cat "$tmp/log") == "$all"$'\n'"rustup target add $target"$'\n'"$want" ]] || no "log: $(cat "$tmp/log")"
rc=0
cross --locked 2>/dev/null || rc=$?
[[ $rc == 2 ]] || no "no target: exit $rc"
echo "cross-clippy.sh: ok"

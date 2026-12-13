#!/usr/bin/env bash
# Test for apt-install.sh, against stand-ins for sudo and apt-get that record their arguments.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
fail=0
no() { echo "FAIL: $*" >&2; fail=1; }

# A lost executable bit made simee's CI fall back to the slow path without a word.
[[ -x "$here/apt-install.sh" ]] || no "apt-install.sh is not executable"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/bin"
cat >"$tmp/bin/sudo" <<'STUB'
#!/usr/bin/env bash
exec "$@"
STUB
cat >"$tmp/bin/apt-get" <<'STUB'
#!/usr/bin/env bash
printf '%s|%s|%s\n' "${DEBIAN_FRONTEND:-}" "${NEEDRESTART_SUSPEND:-}" "$*" >>"$LOG"
STUB
chmod +x "$tmp/bin/sudo" "$tmp/bin/apt-get"
touch "$tmp/auto-update"

out=$(PATH="$tmp/bin:$PATH" LOG="$tmp/log" MAN_DB_AUTO_UPDATE="$tmp/auto-update" "$here/apt-install.sh" pkg-a pkg-b)
[[ ! -e "$tmp/auto-update" ]] || no "man-db auto-update was not removed"
[[ "$out" =~ ^apt-install:\ pkg-a\ pkg-b\ in\ [0-9]+\ s$ ]] || no "no timing line: $out"
mapfile -t calls <"$tmp/log"
[[ ${#calls[@]} -eq 2 ]] || no "want update then install, got ${#calls[@]} calls"
for c in "${calls[@]}"; do
  [[ "$c" == noninteractive\|1\|* ]] || no "env not passed through sudo: $c"
  for flag in -qq Dpkg::Use-Pty=0 Dpkg::Options::=--force-unsafe-io; do
    [[ "$c" == *"$flag"* ]] || no "missing $flag: $c"
  done
done
[[ "${calls[0]}" == *" update" ]] || no "first call is not update: ${calls[0]}"
[[ "${calls[1]}" == *" install -y --no-install-recommends pkg-a pkg-b" ]] || no "install call: ${calls[1]}"

if PATH="$tmp/bin:$PATH" LOG="$tmp/log" "$here/apt-install.sh" >/dev/null 2>&1; then no "no packages should be a usage error"; fi

((fail == 0)) && echo "apt-install.sh: ok"
exit "$fail"

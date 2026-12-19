#!/usr/bin/env bash
# Run real clippy on fixtures/violations.rs.txt and compare where it fires with the marks in the
# file (the lines the unit test expects of lintproto). Needs cargo, clippy and python3.
#   crates/lintproto/scripts/fidelity.sh
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/src"
printf '[package]\nname = "fixture"\nversion = "0.0.0"\nedition = "2024"\n[workspace]\n' > "$work/Cargo.toml"
cp "$here/fixtures/violations.rs.txt" "$work/src/lib.rs"
(cd "$work" && cargo clippy --message-format=json --quiet > "$work/out.json" 2> "$work/err.txt") || { cat "$work/err.txt" >&2; exit 1; }
python3 -I - "$work/out.json" "$work/src/lib.rs" <<'PY'
import json, sys
found = set()
for line in open(sys.argv[1]):
    m = json.loads(line)
    if m.get("reason") != "compiler-message":
        continue
    c = m["message"].get("code")
    if not c or not (c["code"].startswith("clippy::") or c["code"] == "unsafe_code"):
        continue
    spans = [s for s in m["message"]["spans"] if s["is_primary"]]
    found.add((spans[0]["line_start"], c["code"]))
marks = set()
for i, l in enumerate(open(sys.argv[2]), 1):
    if "//~ " in l:
        marks.add((i, l.split("//~ ", 1)[1].strip()))
wanted = {"clippy::dbg_macro", "clippy::todo", "clippy::unwrap_used", "clippy::too_many_arguments",
          "clippy::needless_return", "clippy::redundant_field_names", "clippy::type_complexity", "unsafe_code"}
found = {f for f in found if f[1] in wanted}
for f in sorted(marks - found): print("marked, clippy silent:", f)
for f in sorted(found - marks): print("clippy fires, unmarked:", f)
print("agree" if found == marks else "DISAGREE", len(found), "findings by clippy,", len(marks), "marks")
sys.exit(0 if found == marks else 1)
PY

#!/usr/bin/env bash
# Fails when Rust code uses `unsafe` outside the boundary crates listed in AGENTS.md
# ("Unsafe boundaries"), or when a listed crate lacks the lints that require `// SAFETY:` comments.
# See docs/unsafe-boundaries.md. Usage: scripts/check-unsafe.sh [repo-root]
set -euo pipefail
# Needs bash 4.4+ (inherit_errexit, mapfile); macOS ships 3.2: `brew install bash`.
if ((BASH_VERSINFO[0] < 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] < 4))); then
  echo "$(basename "$0") needs bash 4.4 or newer, not $BASH_VERSION (macOS: brew install bash)" >&2
  exit 2
fi
root=${1:-$(cd "$(dirname "$0")/.." && pwd)}
cd "$root"

# Backticked paths on the bullet lines of the "## Unsafe boundaries" section.
mapfile -t boundaries < <(awk '/^## /{on = ($0 == "## Unsafe boundaries")} on && /^- `/' AGENTS.md |
    sed -E 's/^- `([^`]+)`.*/\1/')

status=0
for dir in "${boundaries[@]}"; do
    manifest="$dir/Cargo.toml"
    if [[ ! -f $manifest ]]; then
        echo "AGENTS.md lists $dir as an unsafe boundary, but $manifest does not exist" >&2
        status=1
        continue
    fi
    for lint in unsafe_op_in_unsafe_fn undocumented_unsafe_blocks multiple_unsafe_ops_per_block; do
        if ! grep -qE "^$lint = \"(deny|forbid)\"" "$manifest"; then
            echo "$manifest: boundary crates must set $lint = \"deny\"" >&2
            status=1
        fi
    done
done

# unsafe blocks, fns, impls, traits, extern blocks, unsafe attributes and lint opt-outs.
pattern='\bunsafe[[:space:]]*(\{|fn\b|impl\b|trait\b|extern\b)|#!?\[unsafe\(|\bunsafe_code\b'
excludes=(--exclude-dir=target --exclude-dir=node_modules --exclude-dir=.git --exclude-dir=.lake)
while IFS= read -r hit; do
    file=${hit%%:*}
    file=${file#./}
    allowed=0
    for dir in "${boundaries[@]}"; do
        [[ $file == "$dir"/* ]] && allowed=1
    done
    # The workspace-wide `forbid` (and a separate workspace's own) is the rule, not a use of it.
    [[ $hit =~ unsafe_code[[:space:]]*=[[:space:]]*\"forbid\" || $hit =~ forbid\(unsafe_code\) ]] && allowed=1
    if ((!allowed)); then
        echo "unsafe outside a listed boundary crate: $hit" >&2
        status=1
    fi
done < <(grep -rnE "${excludes[@]}" --include='*.rs' --include='Cargo.toml' "$pattern" . || true)

if ((status)); then
    echo "Move the unsafe into a boundary crate and list it in AGENTS.md; see docs/unsafe-boundaries.md." >&2
fi
exit "$status"

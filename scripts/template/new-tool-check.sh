#!/usr/bin/env bash
# Scaffolds a throwaway tool from this commit with the new-tool skill and checks what comes out:
# nothing of the template is left, no placeholder is unfilled, every pin resolved. With --build it
# also lints and tests it (a minute, needs the network); without, seconds and no build.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
fail() { echo "new-tool: $*" >&2; exit 1; }

# The scaffold clones `main`: give it this commit under that name.
git clone --quiet --bare "$root" "$dir/template.git"
git -C "$dir/template.git" update-ref refs/heads/main "$(git -C "$root" rev-parse HEAD)"
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid

"$root/.claude/skills/new-tool/scaffold.py" --repo example/my-tool --about "Answers one question." --from "$dir/template.git" "$dir/my-tool"
cd "$dir/my-tool"
[[ -z "$(git status --porcelain)" ]] || fail "the tree isn't clean: $(git status --porcelain)"
[[ "$(git rev-list --count HEAD)" == 1 ]] || fail "expected one commit"
! git grep -nE '(^|[^$])\{\{' || fail "a placeholder is left"
! git grep -niE 'rust-build|kaeawc|\brb[-_]' || fail "a trace of the template is left"
! git grep -nE 'uses: ' -- .github | grep -vE '@[0-9a-f]{40} # v' || fail "an action isn't pinned"

if [[ "${1:-}" == --build ]]; then
  cargo fmt --check
  cargo clippy --quiet --all-targets -- -D warnings
  cargo test --quiet
fi
echo "new-tool: ok"

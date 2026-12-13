# Updating from the template

mek started as a copy of [tinkworks/rust-build](https://github.com/tinkworks/rust-build). A copy keeps no
link to the template's history, so fixes to the shared plumbing (build profiles, lints, CI,
scripts, the test kit) don't arrive by themselves. `.template.toml` records the template, our
names, and the template's tree at the copy:

```bash
scripts/template/update.sh                          # template commits not taken yet, one line each
scripts/template/update.sh --patch | git apply --reject   # their diff, with our names
scripts/template/update.sh --mark                   # after committing: record them as taken
```

The first run adds a `template` remote, finds the template commit whose tree matches the copy and
records it in `.template.toml`; commit that. `--patch` renames the diff with `init.py`'s rules, and
`git apply --reject` applies what fits and leaves a `.rej` file for each hunk that doesn't. Take
what fits, skip the rest, and `--mark` either way so the next list starts after it.

Expect rejects in `.github/workflows/` and `docs/`: mek cut most of the template's CI
([ci.md](ci.md#what-was-cut)), its release machinery and its benchmark rows, and rewrote these
pages.

# syntax-lint

The clippy lints that need no type check, run on each file's syntax: a whole tree in well under a second on every core,
and a file whose bytes are unchanged keeps its earlier answer. `unwrap_used`, `dbg_macro`, `todo`, `too_many_arguments`
and `type_complexity` to start with.

```
syntax-lint [--lint NAME].. [--ignore-suppressions] [--cache FILE] [PATH]..
```

Exit 0: nothing found. 1: a finding. 2: no Rust file under the paths. Each finding is `path:line:column: error: clippy::name`.

A tool of its own: it uses nothing of [mek](https://github.com/tinkworks/mek)'s, and mek is meant to call it as it calls
repo-rules. It lives in mek's workspace until its repository exists. What it covers and what it misses, measured on a
large workspace: [docs/clippy-small-tools.md](../../docs/clippy-small-tools.md).

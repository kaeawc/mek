# nagz

The clippy lints that need no type check, run on each file's syntax: a whole tree in well under a second on every core,
and a file whose bytes are unchanged keeps its earlier answer. `unwrap_used`, `dbg_macro`, `todo`, `too_many_arguments`
and `type_complexity` to start with.

```
nagz [--lint NAME].. [--ignore-suppressions] [--cache FILE] [PATH]..
```

Exit 0: nothing found. 1: a finding. 2: no Rust file under the paths. Each finding is `path:line:column: error: clippy::name`.

The staging copy of what moves to [tinkworks/nagz](https://github.com/tinkworks/nagz): it uses nothing of
[mek](https://github.com/tinkworks/mek)'s, and what moves is listed in the doc below. What it covers and what it misses, measured on a
large workspace: [docs/clippy-small-tools.md](../../docs/clippy-small-tools.md#what-moves-to-tinkworksnagz).

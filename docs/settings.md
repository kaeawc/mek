# Settings

Decided by the owner on 2026-12-13 ([design.md](design.md)): a setting such as trust in local results has
a default on mek's server for every repository, a file in the repository overrides it, and a CR overrides
both. One model, `crates/mek-settings`, read by every feature that has a setting.

## The layers

| Layer | Where | Wins over |
| --- | --- | --- |
| `server` | mek's own defaults: every setting has one | nothing |
| `repository` | `mek.toml` in the repository's root | the server |
| `CR` | `Mek-*` trailers of the CR's commit message | both |

`Settings::get(key)` returns the value and its source: `Resolved { value, source }`. A feature asks for
the setting and may show where it came from.

## `mek.toml`

TOML, like the repository's other files (`ci-verdict.toml`, `repo-rules.toml`), at the root:

```toml
[settings]
trust = "local"
```

## Trailers

In the last paragraph of the commit message, which is not its first, as git reads trailers:

```
Land the parser

Mek-Trust: remote
```

A name is case-insensitive. Trailers that don't start with `Mek-` (`Co-Authored-By`) are not ours.

## Errors

A layer that can't be read is an error naming the layer, the key and what is allowed, so the author fixes
it. Nothing is ignored or falls back to a lower layer:

- an unknown key (`trsut`, `Mek-Trsut`), an unknown table or key outside `[settings]`;
- a value that isn't one of the setting's choices, or isn't a string in the file;
- a trailer that is set twice, a TOML syntax error.

## Settings

| `mek.toml` | Trailer | Choices | Server default | Meaning |
| --- | --- | --- | --- | --- |
| `trust` | `Mek-Trust` | `local`, `remote` | `remote` | Whether a result from the owner's own machine counts. |

Only this one exists: it is the example the tests use, and nothing reads it yet. The agent engine and how
a CR lands ([design.md](design.md)) are settings to add the same way: a `Key` variant, its name, trailer
and choices.

## Not here yet

- The server's defaults are built in (`Settings::builtin_server`); loading them from the server's
  configuration comes with the first feature that needs to change one without a deploy.
- Fetching `mek.toml` from the repository and the CR's message from GitHub (`mek-github`).
- Which repository changes may edit `mek.toml` and how a fork's pull request is read: a fork must not
  raise its own trust. Until that is decided, no feature may read a setting from a fork's files.

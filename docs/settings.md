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
the setting and may show where it came from. `Settings::read` builds the layers for one change.

## Scope

Each setting says which layers may set it (`Key::scope`). A setting that widens what runs or what is
trusted is not the CR's to set: its author could raise their own trust. A value from a layer outside the
scope is ignored and reported as a warning (`Settings::warnings`); the rest is still read.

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

Mek-Example: value
```

No setting a CR may set exists yet, so `Mek-Example` stands for the future ones; `Mek-Trust` is ignored
with a warning.

A name is case-insensitive. Trailers that don't start with `Mek-` (`Co-Authored-By`) are not ours.
Any line of that paragraph that starts with `mek-` and has a colon is read as ours, prose included
(`mek-foo: see the docs`).

## Forks

`mek.toml` is read from the repository's base branch, never from the change: a fork's pull request could
edit its own copy (`Change::repository_file`). The message of a change from a fork is its author's, so
`Change { fork: true }` drops its trailers with a warning: a fork sets nothing for itself.

## Limits

| Input | Limit | Over it |
| --- | --- | --- |
| `mek.toml` | 16 KiB (`MAX_FILE_BYTES`) | an error |
| CR description | 64 KiB (`MAX_MESSAGE_BYTES`) | the CR layer is ignored, with a warning |
| `mek-*` lines in the last paragraph | 32 (`MAX_TRAILERS`) | the CR layer is ignored, with a warning |

## Errors and warnings

`mek.toml` is the maintainers' own, so a mistake in it is an error naming the layer, the key and what is
allowed, and the read fails, falling back to nothing:

- an unknown key (`trsut`), an unknown table or key outside `[settings]`;
- a value that isn't one of the setting's choices, or isn't a string;
- a TOML syntax error, a file over the limit.

The CR is the author's text, so a `mek-*` trailer that is unknown, malformed (a value outside the choices,
none, or a name with spaces) or set twice (the first stands) is skipped with a warning, and so is one
outside its setting's scope. It never fails the read.

## Settings

| `mek.toml` | Trailer | Choices | Server default | Set by | Meaning |
| --- | --- | --- | --- | --- | --- |
| `trust` | none: `Mek-Trust` is ignored with a warning | `remote`, `local` | `remote` | server, repository | Whether a result from the owner's own machine counts. |

Choices are listed most restrictive first; the first is the server's default and what a read falls back to.

Only this one exists: it is the example the tests use, and nothing reads it yet. The agent engine and how
a CR lands ([design.md](design.md)) are settings to add the same way: a `Key` variant, its name, trailer,
choices and scope.

## Not here yet

- The server's defaults are built in (`Settings::builtin_server`); loading them from the server's
  configuration comes with the first feature that needs to change one without a deploy.
- Fetching `mek.toml` from the repository and the CR's message from GitHub (`mek-github`).
- Fetching the base branch's `mek.toml` and the CR's message from GitHub, and whether a change is from a
  fork (`mek-github`). `Settings::read` enforces the fork rule once they are passed in.
- The owner's decision of 2026-12-13 lets a CR override trust. A review found that lets any CR author
  raise their own trust, so trust is set by the server and the repository only; whether a CR may ever
  set it is the owner's to confirm.

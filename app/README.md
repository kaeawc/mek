# mek's app

The app in [Rune](https://github.com/anomalyco/rune), for the web and the desktop. It is a Cargo
workspace of its own, pinned to one Rune revision. Every surface of `mek_ux::SURFACES` is its own
split chunk (`src/surfaces.rs`). Every button, key and palette row dispatches an action id of
`mek_ux::ACTIONS`. Until the backend is served, an action only says which `mek` command would run.

- `src/lib.rs`: the shell. Navigation follows four scopes (`mek_ux::TABS`): you (a rail that
  widens on hover or when pinned; a phone's bottom bar of Inbox, Changes, Issues, Search and You),
  the organization, a directory and a repository, plus a change. A breadcrumb ("northwind /
  payments / ledger ▾") is the switcher, and each scope's tabs sit under it (on a phone, in a sheet:
  three, then "More"). It also holds the command palette (Cmd-K or Ctrl-K), the keymap, routes
  under `/app`, the toast and the sheets.
- `src/org.rs`: organization > directory > repository. Directories are optional and nest; a
  value resolves org, then each directory, then the repository. Each person chooses whether to
  move between repositories by directory or by search alone.
- `src/ui.rs`: the look and every layout rule, written once: a 4-point spacing scale (`sp`), four
  type sizes (12, 14, 16, 20), one filled `Btn::Primary` per screen (a test counts them), lists
  that show what fits the window's height (`budget`; three on a phone) and fold the rest,
  a centre column capped at 720 points with a detail pane beside it on a desktop, `more` for what is a tap away, `sparkline` for trends, and the forms (phone under 600, tablet
  to 1024, small desktop to 1280, wide), `split` for a main and a side column, `cells` (stacked
  rows on a phone), `wide` (code and diffs scroll sideways in their own box), and `hit` (44-point
  targets on a phone).
- `src/activity.rs`: one model of activity. These are Program Status Protocol records: a path id,
  an app, five states, a kind when blocked, and plain-text title and message. The path is the fold.
- `src/live.rs`: the one live model. A `Source` (today a seeded generator, later the server's
  push) streams activity records into a `Feed`; every surface renders from it. Pulled a few times
  a second while the page is visible, never while it is hidden.
- `src/fold.rs`: attention is the budget. Each list starts folded to what needs action, and the
  rest goes into "N more" lines, which open in place. These are pure functions; they stand in for tot.
- `src/delight.rs`: the only motion. Everything else changes in the next frame, with no tween or
  fade. The root sets instant changes, entrances and hover. Five moments get about half a second
  of a check and a soft glow: a merge, main green again, the inbox at zero, the first green run
  and a limit raised. A click dismisses one, and Reduce Motion turns them off. A source scan in
  `src/tests.rs` keeps motion out of every other file.
- First visits cost what second ones do. Once the inbox is up, every other chunk loads, and idle
  turns lay out one surface's text ahead (`Tx::prepare_text`).
- `src/surfaces/<chunk>.rs`: one surface per chunk, with fictional sample data.

## Build

Rust 1.100.1, the root `rust-toolchain.toml` version, because `mek-ux` declares
`rust-version = "1.100"`.

```bash
cd app
cargo test                 # headless: each surface at 360×740, 768×1024, 1024×700 and 1440×900
cargo run                  # desktop
cargo build --release      # desktop, no `tooling` feature
```

The web build uses Rune's `scripts/web-build.sh` from a checkout of the pinned revision. It needs
the `wasm32-unknown-unknown` target, `wasm-bindgen-cli` 0.2.129, Python 3.11 or newer, and the
`rune` CLI (`cargo build -p rune-cli --release` in that checkout, passed as `RUNE_CLI`):

```bash
cd app
RUNE_CLI=<rune>/target/release/rune <rune>/scripts/web-build.sh mek-app --split --dual-gpu --out target/web
```

`--dual-gpu` writes `loader.js`, which picks WebGPU (`app_bg.wasm`) or the fallback variant
(`app-webgl_bg.wasm`). Add `?renderer=webgl` to the page's address to force the fallback. At this
Rune revision the WebGL2 backend is retired, so a browser without WebGPU draws on the CPU canvas
(`CpuFirst::Auto`). It still draws.

`mek serve --app-dir app/target/web` serves the build under `/app/`.

## Measured

All of these were measured on 2026-12-17 on an Apple M3 Max, with no `wasm-opt` installed.

| What | Command | Result |
| --- | --- | --- |
| Web split build, both variants | `web-build.sh mek-app --split --dual-gpu --out target/web` (warm cache) | 129 s |
| `main`, WebGPU | same | 12,812,326 B raw, 4,970,465 gzip, 3,654,960 Brotli |
| `main`, WebGL fallback | same | 12,823,186 B raw, 4,976,022 gzip, 3,658,255 Brotli |
| `shared` | same | 115,822 B raw, 31,375 Brotli |
| Largest surface chunk (inbox) | same | 56,211 B raw, 15,081 Brotli |
| Smallest surface chunk (settings) | same | 8,179 B raw, 3,018 Brotli |
| Rune's own `examples/web-split`, `main` | `web-build.sh web-split --split` in the Rune checkout | 18,787,505 B raw, 5,132,278 Brotli |
| Desktop release build | `cargo build --release` (warm dependencies) | 109 s; binary 44,626,496 B |

Rune's `scripts/check-web-split.mjs` (`verifySplitBuild`) passes on the folder's structure, with
all 13 chunks, `shared`, the manifest and the hashes. It fails the size ceilings of 4 MiB raw and
1,200 KiB Brotli for `main`. The size report (`--size-report`) shows `main` is Rune: `rune_runtime`
is 31.7% of code, `rune_text` 10.2%, and Rune crates take about 80% overall. The app's own code is in
the chunks. Rune's own split example is larger, at 18.8 MB, so the ceiling is below Rune's floor at
this revision without `wasm-opt`.

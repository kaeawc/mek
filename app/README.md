# mek's app

The app in [Rune](https://github.com/anomalyco/rune), for the web and the desktop. It is a Cargo
workspace of its own, pinned to one Rune revision. Every surface of `mek_ux::SURFACES` is its own
split chunk (`src/surfaces.rs`). Every button, key and palette row dispatches an action id of
`mek_ux::ACTIONS`, except those that only arrange the window (opening the palette, the panes) and
those that go somewhere: a surface, a concept, or a thing found by name (`FINDS`), each naming the
`mek` command that reads what it opens.
Until the backend is served, an action only says which `mek` command would run.

- `src/lib.rs`: the shell. Navigation follows four scopes (`mek_ux::TABS`): you, the
  organization, a directory and a repository, plus a change. There is one tab list (`tab_list`): a
  sidebar from a tablet up, one row under the top bar on a phone. It shows the person's pins
  (`mek_ux::nav`, `State::pins`; the Solo preset to start), each at the focused pane's scope or the
  nearest broader one, the open tab wherever it is, then "More" over the rest; the Everything preset
  shows the focused pane's scope's tabs, then yours. "Customize navigation" (`Sheet::Nav`, the
  palette's `app.nav.customize`) picks a preset and pins, unpins and reorders. From a tablet up a person can put it in the row on top instead (`TabPlace`,
  the You menu or the palette's `app.tabs.place`, the app's own action like the panes'); it is
  never both. A breadcrumb ("northwind / payments / ledger ▾") is the switcher. It also draws
  the panes, and holds the command palette (Cmd-K or Ctrl-K), the keymap, routes under `/app`, the
  toast and the sheets.
- `src/welcome.rs`: the question after sign-up at `/app/welcome`, change request or pull request
  (`mek_ux::term`), and its switch in the You menu and the palette (`app.term.switch`). Every label of
  mek-ux's tables that names a change is drawn through `ui::say`, which says the person's word.
- `src/panes.rs`: split panes, as a tree of splits. Split right or down, close (the sibling takes
  the parent's place), maximize, move the focus, set a split's share. Each pane has its own view:
  its route and its view state (`ViewState`: the rows selected, the lens, the overlays, the folds
  open, the detail). The focused pane's lives in `State`'s fields, the others' in the layout, and
  surfaces read them through `State::level`, `repo`, `selected`, `is_open`, `lens` and the like,
  so each pane draws its own view at its own width (`ui::drawing_pane`), the rows of a long list
  too (`ui::vlist`). A split copies the view; then the two diverge. Moving the focus replaces the
  address; only opening something pushes one, so Back walks navigation. In a split, a tablet's
  detail stays inside its pane: the window has at most one modal side sheet. A phone shows the
  focused pane alone, and offers no split. Pane actions (`PANE_ACTIONS`) are the app's own, in
  the palette and the keymap, never in `mek_ux::ACTIONS`. Cmd-D, Shift-Cmd-D and Cmd-W split
  and close as in a terminal (owner, 2026-12-18; Ctrl off macOS), and Cmd-W on the last pane
  closes the window. The rest are one prefix, Cmd-\ (Ctrl-\ off macOS), then a plain key, so
  none is a browser's or a desktop's. A browser tab keeps Cmd-W and doesn't pass it to the page
  (outside an installed app window), so the three also have a chord under the prefix. The
  chord, the palette and the pane's header close a pane but never the window, and on the web
  Cmd-W on the last pane does nothing, since the window is the page. Off macOS, Ctrl-D and
  Ctrl-W reach the keymap even while a text field has focus:

  | Keys | Action |
  | --- | --- |
  | Cmd-D, or Cmd-\ then → | Split right |
  | Shift-Cmd-D, or Cmd-\ then ↓ | Split down |
  | Cmd-\ then F | Maximize or restore the pane |
  | Cmd-W, or Cmd-\ then X | Close the pane (the window, if it is the last) |
  | Cmd-\ then N | Next pane |
  | Cmd-\ then P | Previous pane |
- `src/org.rs`: organization > directory > repository. Directories are optional and nest; a
  value resolves org, then each directory, then the repository. Each person chooses whether to
  move between repositories by directory or by search alone.
- `src/ui.rs`: the look and every layout rule, written once: a 4-point spacing scale (`sp`), four
  type sizes (12, 14, 16, 20), one filled `Btn::Primary` per screen (a test counts them), lists
  that show what fits the window's height (`budget`; three on a phone) and fold the rest,
  a center column capped at 720 points with a detail pane beside it on a desktop, `more` for what is a tap away, `sparkline` for trends, and the forms (phone under 600, tablet
  to 1024, small desktop to 1280, wide), `split` for a main and a side column, `cells` (stacked
  rows on a phone), `wide` (code and diffs scroll sideways in their own box), and `hit` (44-point
  targets on a phone).
- `src/activity.rs`: one model of activity. These are Program Status Protocol records: a path id,
  an app, five states, a kind when blocked, and plain-text title and message. The path is the fold.
- `src/live.rs`: the one live model. A `Source` (today mek-fake's twin, later the server's push)
  streams activity records and clears into a `Feed`; every surface renders from it. Pulled a few
  times a second while the page is visible, never while it is hidden.
- `src/twin.rs`: the source until the server pushes. mek-fake's seeded digital twin of the forge,
  one solo developer's tenant, as the status records the server will send, each under its
  repository. The first pull brings the three hours you were away; then the twin moves 30 times
  faster than the screen, at most 2,000 events a pull, so a long hidden tab catches up over a few
  pulls. A red main that waits on you is a `blocked` record, found through the repository the
  inbox item names, whose message is the first line that fails on main; a red run's message is its
  first error. Merged changes leave with their runs after an hour of the twin's time. main's health
  is the share of repositories whose main is green.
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

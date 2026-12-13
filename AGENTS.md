# mek

A self-hosted CI service: a GitHub App backend that decides which checks a change needs, reuses
earlier results and runs the rest on machines it starts. Only the deployable skeleton exists, from
the [rust-build template](docs/template.md). How it is hosted: [docs/hosting.md](docs/hosting.md).

## Next

In this order, each its own pull request:

1. Webhook receiver, with GitHub's signature checked before the body is parsed.
2. Posting a check run as the GitHub App.
3. Result reuse: answer from an earlier result when the inputs are the same. `crates/mek-classify`
   already lists each job's inputs for this repository.
4. The runner interface, with Fly Machines first, small enough to add another provider.

## Working rules

- Work on a branch and open a pull request: it squash-merges once the `ci` check is green and
  the review has no blocking finding. Never push to `main`: a push there deploys.
- Never commit, print or log a secret. The service's are Fly secrets (docs/hosting.md).
- New dependencies go in root `[workspace.dependencies]` with `default-features = false` and only
  the features used; crates reference them with `{ workspace = true }`. Never add a crate that
  pulls `aws-lc-rs`/`aws-lc-sys` — TLS stays on `ring` (`cargo tree -i aws-lc-rs` must fail).
- One version of every crate (`deny.toml`). If a bump would duplicate a crate a framework also uses
  (`tokio-tungstenite` under axum), match the framework's version and add a Dependabot `ignore`.
  A `skip` in `deny.toml` only for duplicates we can't control, with a reason.
- Time goes through `mek_core::clock::Clock`, sleeps in retry through `Sleeper`: tests use fakes,
  never real waits.
- Tests that need real threads, sockets or processes follow `docs/timing-tests.md`: wait on the
  event (`mek_core::wait::until`), with wall time only as a generous cap. Retries stay off.
- A new operation is a `METHODS` entry in `mek-server/src/methods.rs` first (name, help, `Safety`,
  params, handler); `/api/methods`, `/api/call/{name}`, `mek call` and `mek mcp` pick it up with no
  front code. The e2e table walk calls each through every front: one with required params adds a
  row to `apps/mek/tests/table-walk/fixtures.json`.
- Keep integration tests in `apps/mek/tests/e2e.rs` (one binary). Prefer unit tests in-module.
- Parsers, codecs and state machines get tear property or model tests (`props`/`model` modules,
  fake clock only); a bug they find gets a named regression test (docs/development.md).
  TLA+, loom, Kani: docs/verification.md.
- Data-layer behavior is checked against the real server, not only the fake: write the test once
  as `*_on_test_backend`, opening its store through `test_database()`. Passing on the fake but
  failing on Postgres is a bug.
- A migration must leave the version before it working: deploys roll back, migrations don't.
- Tests leave nothing behind and read nothing from the host. Files go in an
  `mek_testkit::Scratch`; a child that may start its own uses `mek_testkit::spawn_group`. CI runs
  tests under `scripts/leak-check.sh`.
- Platform code: gate the glue, never the logic (pattern: `mek_tls::keyfile`).
- Sizes from outside (network, files, CLI) use checked math: a module that parses them sets
  `#![deny(clippy::arithmetic_side_effects)]` and uses `checked_*`/`try_from`.
- Line coverage has a floor (`COVERAGE_FLOOR`, `make coverage`): raise it, never lower it.
- No `unsafe` outside the crates in "Unsafe boundaries" below (`scripts/check-unsafe.sh`).
- Web: schedule through `Timer` (`web/src/lib/timer.ts`), never bare `setTimeout`; pages take the
  `ApiClient` interface, and tests use `test/fakes` instead of mocking libraries. After changing a
  serialized DTO, run `make types` and commit `web/src/api/gen`.
- A number in a doc was measured: say when, where and with which command.

## Layout

Parallel PRs conflict on shared append points and long lines, not on code:

- One item per line, sorted where order doesn't matter. No length-typed arrays (`[T; N]`) for
  registries.
- A new entry goes in its own file where the tool allows it: migrations in
  `crates/mek-db/migrations/`, a subcommand in `apps/mek/src/cmd/`.
- Tables that mirror code are checked against it: the README's command and route tables (e2e), the
  TS types (`make types`).

## CI and deploys

Three jobs, because each one costs a minute or more: `check`, `policy` and the required `ci`. Add a
step, not a job; what was cut is in docs/ci.md. When CI passes on main, `deploy.yml` deploys that
commit to Fly.

## Build & validate

```bash
cargo c                      # check --all-targets
cargo t                      # nextest run (or: cargo test)
cargo lint                   # clippy --all-targets -D warnings
cargo fmt --all
cargo deny check             # dependency policy (make tools installs it)
make web-test                # web: lint, types, unit tests + coverage gate, knip, build (bun)
make web-e2e                 # web: Playwright + axe; not in CI
scripts/prepush.sh           # CI's commands for what changed (hook: make hooks)
# On real servers: MEK_TEST_DATABASE_URL and MEK_TEST_VALKEY_URL set, as CI's `check` does
cargo nextest run -p mek --features postgres,valkey --test e2e -E 'test(/postgres|valkey|on_test_backend/)'
```

After any change: `cargo c && cargo lint && cargo t`. Before pushing: `scripts/prepush.sh`.

## Unsafe boundaries

The only paths allowed to use `unsafe`; a new one follows docs/unsafe-boundaries.md.

None yet: no crate may use `unsafe`.

## Map

- `apps/mek` — CLI; one module per subcommand under `src/cmd/`. `serve` is what Fly runs.
- `crates/mek-classify` — which CI jobs a change needs (`changes.sh`'s rules), per-job inputs, audit of files tests read (`ci/runtime-reads.txt`).
- `crates/mek-client` — `HttpClient` (custom TCP+TLS connector, ALPN h2), `ws`, `loadgen`.
- `crates/mek-core` — clock, idgen, random, retry, circuitbreaker, ratelimit, kv, eventbus, paginator, stats, wait.
- `crates/mek-db` — Postgres pool + TLS (feature `postgres`), golang-migrate-compatible migrations, `ValkeyCache` (feature `valkey`).
- `crates/mek-jobs` — background jobs: `MemStore`, `PgStore` (feature `postgres`), `Runner`, the `Store` contract suite.
- `crates/mek-server` — axum router (`api.rs`), capability table (`methods.rs`) and its MCP front, serve loop, probes, `UserStore`.
- `crates/mek-telemetry` — logs, OpenTelemetry (feature `otel`), Prometheus metrics.
- `crates/mek-testkit` — test support (dev-dependency only): `Scratch`, `spawn_group`.
- `crates/mek-tls` — rustls (ring) configs, self-signed certs, key file permissions.
- `crates/mek-tokens` — HS256 tokens.
- `crates/mek-web` — embeds `web/dist` (feature `web`).
- `web/` — TypeScript SPA (bun): `src/routes/`, `src/api/` (`gen/` is generated), `test/`, `e2e/`.
- `fly.toml`, `.github/workflows/deploy.yml` — hosting (docs/hosting.md).

# mek

mek will be a self-hosted CI service. GitHub keeps the code and the pull requests; mek is the
backend of a GitHub App that:

1. gets a webhook when something is pushed;
2. decides which checks the change needs;
3. answers from an earlier result when the inputs are the same;
4. otherwise runs the job on a machine it starts, Fly Machines first, behind a small interface so
   that another provider can be added;
5. posts the result as a check.

**None of that exists yet.** What is here is a skeleton that builds, is tested and can be deployed:
an HTTP server with a health check, a database with migrations, a background job queue and a web
page. All of it is the sample code of the
[rust-build template](docs/template.md), and its users and tokens API is a demonstration with no
authentication. What comes next, in order, is in [AGENTS.md](AGENTS.md#next).

How it is hosted, and the one-time setup: [docs/hosting.md](docs/hosting.md).

## Quick start

```bash
cargo run -p mek -- serve        # http://127.0.0.1:8080, data in memory
cargo run -p mek -- admin status # liveness, readiness, protocol, uptime
```

With Postgres, through Docker:

```bash
cargo run -p mek -- devup up postgres && eval "$(cargo run -q -p mek -- devup env)"
cargo run -p mek --features postgres -- serve --migrate
```

`DATABASE_URL` is the app's database. `DATABASE_URL_DIRECT` is the same database without a
connection pooler in between, for migrations and the job queue's `LISTEN`; leave it out when there
is no pooler. `sslmode` is `disable`, `prefer` (the default) or `require`. `VALKEY_URL` moves the
response cache into Valkey (feature `valkey`).

### Commands

`mek --help` lists them; `mek <command> --help` gives the flags. Only `serve` and `migrate` matter
to the hosted service.

| Command | |
| --- | --- |
| `mek serve` | the server (`--database-url`, `--migrate`, `--jobs`) |
| `mek migrate status\|up\|up-one\|down\|force\|list` | schema migrations (`--fake` needs no database) |
| `mek jobs ping\|counts\|work` | enqueue, count and run background jobs |
| `mek admin users\|health\|traffic\|status` | inspect a running server over its API (`--url`, `--json`) |
| `mek call`, `mek mcp` | the capability table from the command line, or as an MCP server over stdio |
| `mek get`, `mek ws`, `mek loadgen` | HTTP/1.1 + HTTP/2 client, WebSocket client, load generator |
| `mek token`, `mek cert`, `mek env` | HS256 tokens, self-signed certificates, `.env` presets |
| `mek devup up\|down\|ps\|logs\|restart\|env` | the local stack in [docker-compose.yml](docker-compose.yml) |
| `mek scaffold crate\|command\|handler <name>` | generate a new crate, subcommand or handler (`--dry-run`; never overwrites) |
| `mek inspect --scenario steady\|bursty\|noisy` | the event bus under load, as a streaming report |

### API

Everything but the first two routes is the template's sample.

| Route | |
| --- | --- |
| `GET /healthz` | liveness (store ping cached 5 s), `cache-control: no-store` |
| `GET /readyz` | readiness: all probes; 503 once shutdown starts so load balancers drain |
| `GET /api/info` | negotiated HTTP version, peer address, uptime |
| `GET /api/users?pageSize=&cursor=` | cursor-paginated, cached 30 s (`x-cache: hit|miss`) |
| `POST /api/users` | `{"name": ...}`; invalidates the cache |
| `POST /api/token`, `GET /api/me` | issue / verify HS256 bearer tokens |
| `GET /api/admin/traffic` | per-route counts and latency, keyed by matched route |
| `GET /api/admin/healthchecks` | probe results with latency |
| `GET /api/methods` | the capability table: each method's name, safety class and params |
| `POST /api/call/{name}` | call a table method with a JSON params object (`Content-Type: application/json`) |
| `/ws` | WebSocket echo (HTTP/1.1 upgrade or HTTP/2 extended CONNECT) |
| `GET /metrics` | Prometheus text: request counts and latency per route (and job counters with `--jobs`) |

Errors use one envelope: `{"error": {"code": "...", "message": "..."}}`.

## The fast loop

```bash
cargo c        # alias: check --all-targets: no codegen, no link
cargo t        # alias: nextest run
cargo lint     # alias: clippy --all-targets -D warnings
make tools     # CI's tools as prebuilt binaries
make serve-web # build the web UI, then serve it on :8080 (needs bun)
scripts/prepush.sh  # before pushing: CI's commands for what you changed, fastest first
```

More: [docs/development.md](docs/development.md). CI and what it leaves out:
[docs/ci.md](docs/ci.md). The second build, with Bazel: [docs/bazel.md](docs/bazel.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT)
at your option, the Rust ecosystem's usual dual license. Unless you explicitly state otherwise, any
contribution intentionally submitted for inclusion in this project by you, as defined in the
Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

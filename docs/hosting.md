# Hosting

mek runs as one container on [Fly](https://fly.io), with its database on [Neon](https://neon.tech).

| What | Where |
| --- | --- |
| App | Fly app `mek`, <https://mek.fly.dev>, one `shared-cpu-1x` machine with 1 GB in `iad`, always running ([fly.toml](../fly.toml)) |
| Image | [ci/Dockerfile](../ci/Dockerfile) with the `postgres` feature, built on Fly's builder |
| Database | Neon Postgres in AWS us-east-1, next to `iad`. Nothing is stored on Fly: no volume, no Fly Postgres |
| Health | Fly asks `/healthz` every 15 s. It answers without asking the database |
| Deploys | [deploy.yml](../.github/workflows/deploy.yml), after CI passes on a push to main |

## What a stranger can reach

| Address | What | Who |
| --- | --- | --- |
| `https://mek.fly.dev/` | a static page that says what this is | anyone |
| `https://mek.fly.dev/healthz` | `{"status":"ok"}` | anyone |
| port 9091: `/metrics`, `/readyz` | request counts and latency; database probe | Fly's private network: its Prometheus, and the owner through `fly proxy 9091 --app mek` |

Every other public path is a 404. Without `MEK_INTERNAL_ADDR`, metrics and readiness aren't served
at all.

## How it starts

`mek serve` reads these from its environment. `fly.toml` sets the first three; the rest are Fly
secrets. None has a default that has to be kept secret.

| Variable | What | If unset |
| --- | --- | --- |
| `MEK_ADDR` | address to listen on, public | `127.0.0.1:8080` |
| `MEK_INTERNAL_ADDR` | address for metrics and readiness, not public | they aren't served |
| `MEK_MIGRATE_ON_BOOT` | apply pending migrations before listening | no migrations |
| `DATABASE_URL` | the app's queries: Neon's **pooled** URL | no database |
| `DATABASE_URL_DIRECT` | migrations and the job queue's `LISTEN`: Neon's **direct** URL | `DATABASE_URL` |

- **Without `DATABASE_URL`** it logs a warning and answers the health check, so the first deploy can
  come before the database.
- **With it**, it applies pending migrations, asks the database once, then listens. A failed
  migration or an unreachable database stops the boot: the machine never becomes healthy, so the
  deploy fails.
- Migrations hold a session lock, which Neon's pooler doesn't keep. That is why they need the
  direct URL.

## One-time setup

Run these in order, signed in to `gh` and `fly`. None of them prints a secret.

For `kaeawc/mek`, all of it was done on 2026-12-13 except the database, steps 5 and 6: mek runs at
<https://mek.fly.dev>, and each merge to main deploys. The commands stay here for anyone who hosts
their own: put your repository and app name in them.

1. Create the Fly app. The name is global, so this fails if someone else has it; then change it in
   `fly.toml`, `deploy.yml` and here.

   ```bash
   fly apps create mek
   ```

2. Create the `production` environment, which only main may use.

   ```bash
   printf '{"deployment_branch_policy":{"protected_branches":false,"custom_branch_policies":true}}' | gh api -X PUT repos/kaeawc/mek/environments/production --input - --silent
   ```

   ```bash
   gh api -X POST repos/kaeawc/mek/environments/production/deployment-branch-policies -f name=main --silent
   ```

3. Create a deploy token that can only touch this app, straight into the environment. It lasts a
   year.

   ```bash
   fly tokens create deploy --app mek --expiry 8760h | gh secret set FLY_API_TOKEN --env production -R kaeawc/mek
   ```

4. Deploy. The next merge to main does it; or re-run the last Deploy run, which had no token:

   ```bash
   gh run rerun -R kaeawc/mek "$(gh run list -R kaeawc/mek -w deploy.yml -L 1 --json databaseId -q '.[0].databaseId')"
   ```

   When it has finished:

   ```bash
   curl -fsS https://mek.fly.dev/healthz
   ```

5. Create a Neon project in AWS us-east-1. In its "Connect" dialog turn connection pooling **off**,
   copy the URL, and run this. `pbpaste` reads the macOS clipboard.

   ```bash
   pbpaste | sed -e 's/&channel_binding=require//' -e 's/^/DATABASE_URL_DIRECT=/' | fly secrets import --app mek --stage
   ```

   Turn connection pooling **on**, copy the URL again, and run this. It restarts the machine with
   both URLs.

   ```bash
   pbpaste | sed -e 's/&channel_binding=require//' -e 's/^/DATABASE_URL=/' | fly secrets import --app mek
   ```

   Then empty the clipboard:

   ```bash
   pbcopy </dev/null
   ```

   Neon's copied URL ends in `channel_binding=require`, which mek's Postgres client can't do: with
   it, every connection fails. Without it the connection still uses TLS and checks the certificate.

6. Check that it migrated: the log says `migrations applied` and `postgres=true`.

   ```bash
   fly logs --app mek --no-tail
   ```

7. Let people report a security problem privately:

   ```bash
   gh api -X PUT repos/kaeawc/mek/private-vulnerability-reporting --silent
   ```

On GitHub, also require the `ci` check on main (here with a ruleset), and under Settings, Actions,
General choose "Require approval for all external contributors": CI runs a pull request's own code. If
Actions are limited to chosen ones, allow `superfly/flyctl-actions`, `Swatinem/rust-cache` and
`taiki-e/install-action`.

## Deploys

A push to main runs CI; when it passes, `deploy.yml` deploys that commit, waits for Fly's health
check, then asks the public address. Without `FLY_API_TOKEN` it says it deployed nothing and passes.

A pull request, from a fork or not, can't deploy or read the token: CI has no secret, `deploy.yml`
runs only after a push to this repository's main, and the `production` environment refuses every
other branch. An e2e test keeps the first two true.

To roll back, re-run the Deploy run of the last good commit: it deploys that commit again. The
next merge to main deploys forward. Migrations are not rolled back, so a migration must leave the
previous version working.

## How often it asks the database

Neon suspends a database that nobody queries, and bills the hours it is awake.

- **As deployed, idle: never**, after the one ping at boot.
- `/readyz` asks once per request. Nothing calls it on a schedule.
- **With the job queue on** (`MEK_JOBS`, which `fly.toml` leaves off), an idle server asks four
  times a second, about 350,000 times a day, and Neon never suspends: each second it looks for a
  job, rescues stuck ones, deletes old ones and counts them for the metrics.

That has to change before the queue is turned on, and asking less often isn't enough. Neon suspends after
[5 minutes](https://neon.com/docs/introduction/scale-to-zero) without a query, so a poll every 5 minutes
keeps it awake all month, and one every 15 minutes still
[about 40% of it](https://neon.com/guides/why-cron-job-keeps-neon-awake). `LISTEN` doesn't help: when Neon
suspends it closes the connection and [forgets it](https://neon.com/docs/reference/compatibility). But mek is
one process, so it needs neither:

- A new job is announced in memory, after it is written.
- The table is read once at start, for what an earlier mek left.
- A timer asks only while a run is open.

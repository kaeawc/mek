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
| `https://mek.fly.dev/github/webhook` | takes a delivery, once [the GitHub App](#the-first-check) is set up; a 404 before | whoever has the webhook secret: GitHub. Others get a 401 |
| port 9091: `/metrics`, `/readyz` | request counts and latency; database probe | Fly's private network: its Prometheus, and the owner through `fly proxy 9091 --app mek` |

Every other public path is a 404. Without `MEK_INTERNAL_ADDR`, metrics and readiness aren't served
at all.

## How it starts

`mek serve` reads these from its environment. `fly.toml` sets the first three; the rest are Fly
secrets. None has a default that has to be kept secret. The GitHub App's are [below](#the-first-check).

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

Once `kaeawc/mek` is on GitHub, run these in order, signed in to `gh` and `fly`. None of them
prints a secret.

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

On GitHub, also require the `ci` check on main, and under Settings, Actions, General choose
"Require approval for all external contributors": CI runs a pull request's own code. If Actions are
limited to chosen ones, allow `superfly/flyctl-actions`, `Swatinem/rust-cache` and
`taiki-e/install-action`.

## The first check

mek can post one check, `mek / Cargo.lock`, on the pull requests of the repositories in `fly.toml`'s
`MEK_GITHUB_REPOSITORIES`. It does that as a GitHub App, which needs three secrets. Without them mek
starts as before and `/github/webhook` is a 404. With only some of them it doesn't start, so that
deploy fails and the old version stays.

Until [lock-rules](https://github.com/kaeawc/lock-rules) 0.4 is released, a stand-in judges the file: the
check is green if `Cargo.lock` is unchanged, and grey ("not judged") if it changed. Don't require it.
It is red when the file can't be judged: over 512 KiB, not text, added, removed, or over 10 seconds of
work.

The App has these permissions and one event, `Pull request`:

| Permission | Level | For |
| --- | --- | --- |
| Checks | write | posting the check, and finding the one it already posted |
| Contents | read | `Cargo.lock` at two commits, and where the branch left its target |
| Pull requests | read | the event, and whether the pull request is open and at which commit |

GitHub adds Metadata, read, to every App. Nothing else is needed yet: writing to Actions comes with the
step that starts `ci.yml`. mek asks for each token with exactly these, for one repository.

### Switching it on

mek has to be deployed first (steps 3 and 4 above). No secret is shown, saved in a file or typed.

1. Check that `fly` works, because GitHub gives the secrets only once:

   ```bash
   fly status --app mek
   ```

2. Open the form and press its button. GitHub shows the App before it creates it; its name must be
   unique on GitHub, so change it there if it is taken.

   ```bash
   open ci/github-app.html
   ```

3. The browser then goes to an address on `localhost` that doesn't load. That is expected: copy the
   whole address. It has a code that works once, within an hour. This command trades the code for the
   App's id, key and webhook secret and sends them straight to Fly, which restarts mek with them:

   ```bash
   gh api -X POST "app-manifests/$(pbpaste | sed -E 's/.*[?&]code=([A-Za-z0-9]+).*/\1/')/conversions" --jq '"MEK_GITHUB_APP_ID=\(.id)", "MEK_GITHUB_WEBHOOK_SECRET=\(.webhook_secret)", "MEK_GITHUB_APP_KEY=\(.pem | @base64)"' | fly secrets import --app mek
   ```

4. Install the App: on <https://github.com/settings/apps>, choose it, then "Install App", your account,
   and "Only select repositories" with the ones in `MEK_GITHUB_REPOSITORIES`.

5. Open a pull request, or push to one. Its check appears within seconds, and the log says
   `looked at a pull request`:

   ```bash
   fly logs --app mek --no-tail
   ```

If step 3 fails after GitHub answered, or to replace the secrets: delete the App on GitHub and start
again at step 2. To switch the check off:

```bash
fly secrets unset --app mek MEK_GITHUB_APP_ID MEK_GITHUB_APP_KEY MEK_GITHUB_WEBHOOK_SECRET
```

### What can go wrong

- **mek is down or restarts:** GitHub doesn't send a delivery again by itself, and mek keeps the waiting
  ones in memory. On a normal stop it finishes them, for up to 10 seconds. After that, push again, or
  on the App's page, "Advanced", redeliver.
- **A delivery comes twice, late or from someone who recorded it:** nothing changes. mek asks GitHub how
  the pull request is now, and doesn't post a check that is already there. Two meks at the same moment,
  as during a deploy, can both post it, with the same answer.
- **GitHub fails:** mek tries four times within some seconds, then logs the error. No check appears.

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
- **With the job queue on** (`MEK_JOBS`, which `fly.toml` leaves off), an idle server asks four
  times a second, about 350,000 times a day, and Neon never suspends: each second it looks for a
  job, rescues stuck ones, deletes old ones and counts them for the metrics. `LISTEN` already wakes
  it for new jobs, so these polls can be minutes apart. That has to change before the queue is
  turned on.
- `/readyz` asks once per request. Nothing calls it on a schedule.

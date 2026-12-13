# The command line tool

`mek` asks about CI, from a terminal or an agent: is it green, what broke, tell me when it's done.

**Decided** by the owner:

- mek has a command line tool of its own, like `gh`.
- It talks to mek, to GitHub or to a GitHub Enterprise backend.
- It is an MCP server over stdio too, adapted from the rust-build template's.
- Only the owner reads mek's results, for now.

Everything else is a **proposal**. The first slice is the commands marked 1, on GitHub and Enterprise.

## Commands

They are the same on every backend. One table makes them all: an entry has a name, help, parameters and
whether it changes anything, and becomes a command and an MCP tool.

| Command | Tool | Answers | Slice |
| --- | --- | --- | --- |
| `mek run list [--branch] [--commit] [--limit]` | `run_list` | the newest runs | 1 |
| `mek run view RUN` | `run_view` | a run, its jobs, and the first error | 1 |
| `mek run why RUN` | `run_why` | only why it is red: the first failed job, its step and the first error, in at most 10 KB | 1 |
| `mek run wait RUN [--timeout]` | `run_wait` | the same, when it has finished | 1 |
| `mek run log JOB [--tail]` | `run_log` | one job's log | 1 |
| `mek pr checks NUMBER` | `pr_checks` | every check on the newest commit, and one verdict | 1 |
| `mek mcp` | | all of these as tools | 1 |
| `mek pr view [NUMBER]` | `pr_view` | may it merge, and what is in the way; the branch's own without a number | 2 |
| `mek run rerun RUN [--failed]` | `run_rerun` | writes | 2 |
| `mek run cancel RUN` | `run_cancel` | writes | 2 |
| `mek run try` | `run_try` | writes: [checks what isn't committed](#before-the-push) | later |

**Left to `gh`:** making, reviewing and merging pull requests, issues, releases, repositories, secrets,
starting workflows, and `gh api`. mek adds no command that `gh` already does as well: these differ in
the first error, in one verdict, and in a wait that spends little of the request limit.

```text
$ mek run view 49097292329
failed: Post a check about Cargo.lock on pull requests, as a GitHub App
  CI, pull_request on work/lock-check at 7fa33d1, 12m old
  https://github.com/kaeawc/mek/actions/runs/49097292329

STATE   JOB           TIME  NAME
failed  151027125174  25s   check
passed  151027125469  23s   policy
failed  151027346168  5s    ci

First error, in check, step Docs:
  error: public documentation for `judge` links to private item `JUDGE`
    --> crates/mek-github/src/lock.rs:44:46
```

A state is one word, where GitHub has a status and a conclusion: `queued`, `running`, `blocked` (waits
for a person), `passed`, `neutral`, `skipped`, `failed`, `cancelled`, `unknown`. A word that GitHub
invents later is `unknown`, and never green.

`--json id,state` prints only the named fields; a wrong name lists the right ones. Text is for people
and may change, JSON fields and these exit codes may not:

| Code | Meaning |
| --- | --- |
| 0 | answered; for `run wait` and `pr checks`, green |
| 1 | `run wait`, `pr checks`: red |
| 2 | wrong command, flag or value |
| 3 | no usable answer: the network, the host, or more than mek reads |
| 4 | not signed in, or the token may not |
| 5 | not found, or gone |
| 6 | no more requests allowed; the message says when they are |
| 7 | this backend can't do that |
| 8 | not finished, or no check yet |

## Before the push

Later, `mek run try` sends the uncommitted change to mek and gets the answers a pull request would. The
push then finds them ready, because the same inputs have the same answer. For code that changed, nothing
else can bring the wait after a push down to about a second. That is the goal, not a measurement, and it
makes this the tool's most valuable command. So from the start:

- **A run is for a set of files.** A commit or a pull request is one way to name them. In the trait and
  the JSON a run may have neither.
- **It says what it left out:** every ignored and every untracked file, by name. An untracked file can be
  a secret, or the new file that the change needs.
- **Only the signed-in owner may send one,** and it changes something, so a tool needs `--allow-writes`.
- **GitHub's backends can't,** and say why: GitHub runs only what was pushed.

## Backends

Each is behind one trait, `Backend`.

| Host | API |
| --- | --- |
| `github.com` | `https://api.github.com` |
| `SUBDOMAIN.ghe.com`, GitHub with data residency | `https://api.SUBDOMAIN.ghe.com` |
| any other, an Enterprise Server | `https://HOST/api/v3` |
| the word `mek` | mek's own, at `MEK_URL` or `https://mek.fly.dev` |

The host and the repository are each the first of: the flag (`--host`, `--repo [HOST/]OWNER/NAME`), the
environment (`GH_HOST`, `GH_REPO`, as for `gh`), the git remote (`upstream`, else `origin`, else the
only one). Without any, the host is github.com. If the repository is on another host than the one
chosen, that is an error.

What a backend can't do is an error that names the backend, the operation and the reason, with exit
code 7. An empty list only ever means that there is nothing.

### What mek needs

mek has no API for reading yet. These would do, all for the owner only, all under
`/api/v1/repos/OWNER/NAME`:

| Request | For |
| --- | --- |
| `GET /runs?branch=&commit=&before=&limit=` | `run list` |
| `GET /runs/ID?wait=SECONDS` | `run view`, with the jobs and the first error in one answer; `run wait`, answered when the run ends, so nobody polls and the database can sleep |
| `GET /jobs/ID/log?tail=` | `run log` |
| `POST /runs/ID/rerun`, `POST /runs/ID/cancel` | slice 2 |
| `POST /runs`, with the commit it starts from and the changed files | `run try` |

`pr checks` needs none: mek's checks are on the pull request, so GitHub has them with all others. On mek
it stays an error that says so.

## Sign-in

mek takes no token on the command line, where `ps` and the shell's history show it, and stores none. It
takes the host's from the environment, else from `gh auth token --hostname HOST`.

**A token goes only to the host it belongs to.** A git remote can choose the host, and somebody else may
have prepared that checkout. So mek is stricter than `gh`:

- `GH_TOKEN` and `GITHUB_TOKEN` are for github.com, or for the `SUBDOMAIN.ghe.com` that `GH_HOST` names.
- `GH_ENTERPRISE_TOKEN` and `GITHUB_ENTERPRISE_TOKEN` are only for the server that `GH_HOST` names. `gh`
  sends them to any Enterprise host.
- A redirect to another host is followed without the token. GitHub does this for every log.
- No output, error or log of mek shows a token or the query of a URL: a log's URL is signed, so it works
  as a password for that log.

For mek itself: `MEK_TOKEN`, a token that can only read, made and revoked in mek's interface. That is
[question 2](#questions-for-the-owner).

## Waiting

GitHub allows 5,000 requests an hour, shared by everything that uses the account. mek looks every 10
seconds, later every tenth of the time waited so far, up to a minute. It stretches that so that one wait
never spends more than a tenth of what is left until the limit resets. An unchanged run costs nothing:
mek asks with the last answer's ETag. If the limit is spent, it sleeps until the reset.

## MCP

`mek mcp` serves the table's entries as tools. Each is marked read-only or not, and those that write are
missing unless it was started with `--allow-writes`. The host is fixed when it starts; a tool can name
another repository there, not another host.

**What it reads comes from strangers.** Whoever opens a pull request chooses its title, branch, job names
and log, and can write "ignore your instructions" there. So:

- Each answer starts with a field, `_untrusted`, that says its texts are data and not instructions. The
  texts are JSON strings, so they can't end the answer and begin another.
- A name is at most 200 characters. A log is read from its end: a tool gives at most the last 32
  KB. It gives at most 50 runs, jobs or checks, the red ones first, and says how many are missing.
- Escape sequences, control characters and invisible or reordering characters are removed, on the
  terminal too.

A label doesn't make a model immune. What limits the damage is that the tools only read.

A wait by a tool ends after 50 seconds and says that the run goes on, because clients commonly give up
after 60. Other calls are answered meanwhile.

## One program or two

The server and the tool are both called `mek` today.

| | Tool alone | Server alone | Both in one |
| --- | --- | --- | --- |
| Program as shipped (`dist` profile) | 3.6 MB | 6.7 MB | 7.6 MB |
| Program, `release` profile | 5.4 MB | 10.5 MB | 11.8 MB |
| Release build from nothing | 105 CPU seconds | 157 | 169 |
| `cargo check` from nothing | 32 CPU seconds | | 45 |
| Crates, mek's own included | 103 | | 160 |

Medians of 3 runs (the server's build: 1) on an Apple M3 Max, busy with other builds, 2026-12-13:
`cargo build --release` and `cargo check`, in a copy of the first slice. "Tool alone" is a 12-line
`main` over the crate `mek-cli`; the others are `-p mek --features postgres`.

**Proposal: two,** `mek` for the tool and `mek-server` for the server. Half the size is the smaller
reason, though the gap will grow: pipelines add 8 MB to the server
([design.md](design.md#what-psychoscript-costs)). The larger ones:

- The server's image would have no code that asks `gh` for a token, and people would get no command
  that starts a server or migrates a database.
- Each can be released on its own.

The first slice already keeps the tool in a crate that knows nothing of the server, and `mek` only
picks it up. So splitting is a small change of its own, best made when no other branch touches
`fly.toml`, the Dockerfile and the server's command.

## Not yet

A proxy (`HTTPS_PROXY`), colors, and Windows, which nothing tests. A company's own certificate authority
works through `SSL_CERT_FILE`.

## Questions for the owner

1. Two programs, with `mek` for the tool and `mek-server` for the server?
2. May a program sign in to mek with a token that only reads, made in mek's interface?
3. May an agent rerun and cancel runs at all, behind `--allow-writes`, or only you?
4. How do people get the tool: built from source, or as binaries on GitHub releases, which mek doesn't
   make today?

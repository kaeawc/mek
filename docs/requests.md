# Requests from strangers

A stranger, someone with no role in a tenant, can send one of its repositories a request: not an
issue (docs/platform.md, "Strangers, trust and governance"; #74). Requests are kept where no agent
reads them, so a stranger's words can't reach an agent as instructions.

## Where they are kept

In their own table, `mek_stranger_request` (migration `000012_stranger_requests`), through
`mek_server::requests`: `MemRequests` without a database, `PgRequests` with one, and one contract suite
for both (`stranger_requests_on_test_backend`). No other table refers to it.

## Sending one

`POST /api/repos/{owner}/{repo}/requests` with `{"title": "...", "body": "..."}`, no token. In order:

| Check | Refused with |
| --- | --- |
| all strangers together: 1 a second, 10 at once | 429 `rate_limited` |
| `Content-Length` over 32 KiB | 413 |
| not a GitHub owner and repository name | 400 `bad_name` |
| no token in `MEK_API_TOKENS` names the tenant | 404 |
| the body read past 32 KiB | 413 |
| not that JSON, or another field | 400 `malformed` |
| an empty title, a title over 200 characters or a body over 4,000, once cleaned | 400 `bad_request` |
| erk finds a secret in it | 422 `secret`; nothing is kept |
| erk can't scan it | 503 `scan_failed`; nothing is kept |
| the repository keeps 1,000 already | 429 `full` |

Text is cleaned as `mek_core::text` cleans what strangers write everywhere: no terminal escape
sequences, no control characters but the newline and the tab, nothing invisible or that reorders a
line. It answers 202 `{"status": "received"}` and nothing else: no id, nothing of what is kept.

## Reading them

`GET /api/repos/{owner}/{repo}/requests` (`?limit=`, at most 100), newest first, to a token of
`MEK_API_TOKENS` whose principal is a person (`user:`) with `maintain` or `admin` in the tenant.
`settings::allows` says no for every agent grant, and the route refuses an agent's principal before it
asks: both answer 403.

No command or MCP tool reads them: `mek-cli`, which makes both from one table of operations, does not
depend on `mek-server` and never names the route. The e2e suite checks that, and asks every public
route with every agent token for a request it holds (`no_agent_token_gets_a_strangers_request_from_any_route`).

## Not here yet

- Who sent it. mek has no sign-in yet, so a request is anonymous: a maintainer can't reply, promote
  the person or block them until a stranger signs in with GitHub.
- How long they are kept, and removing one: undecided. A repository refuses more past 1,000.
- A maintainer's view in the app and a person-only command; the inbox item a new request makes.

# GitHub-compatible API

mek plans to let `gh` (through `GH_HOST`) and waaagh's scripts point at a mek instance and work
unchanged. This is the subset of GitHub's REST and GraphQL API those scripts use (#101).

**Nothing is served yet.** mek has no repository mirror (#51), no issue store (#52) and no runs of
its own exposed over HTTP; its GitHub App posts checks to GitHub instead of serving check runs.
Every row below is therefore **not served**, with the one thing that would make it served.

An unserved API shape answers **501 Not Implemented** with the standard error envelope
(`{"error": {"code": "not_implemented", "message": "..."}}`): any path starting with `/repos/`, and
exactly `/graphql`, `/user` and `/rate_limit`. Every other unknown path is a **404**; `/repos` with
no trailing slash does not match and stays 404.

## Pull requests

| Endpoint or command | Status | What would make it served |
| --- | --- | --- |
| `gh pr list` | not served | a pull-request store fed by a mirror (#51) |
| `gh pr view` | not served | a pull-request store with files, labels and checks |
| `gh pr create` | not served | a pull-request write path onto the mirror |
| `gh pr edit` | not served | a pull-request write path onto the mirror |
| `gh pr ready` | not served | a draft-state field and write path in the store |
| `gh pr merge` | not served | a merge path with GitHub or local git |
| `gh pr review` | not served | a review store and write path |
| `gh pr comment` | not served | a comment store and write path |
| `gh pr update-branch` | not served | a branch update path on the mirror |
| `GET repos/{r}/pulls` | not served | a pull-request store fed by a mirror (#51) |
| `GET repos/{r}/pulls/{n}` | not served | a pull-request store fed by a mirror (#51) |
| `GET repos/{r}/pulls/{n}/files` | not served | the mirror's changed-file list for a pull request |
| `GET repos/{r}/pulls/{n}/commits` | not served | the mirror's commit list for a pull request |
| `GET repos/{r}/pulls/{n}/reviews` | not served | a review store |
| `POST repos/{r}/pulls/{n}/comments/{id}/replies` | not served | a review-comment store and write path |
| `PUT repos/{r}/pulls/{n}/merge` | not served | a merge path with GitHub or local git |
| `POST repos/{r}/pulls/{n}/update-branch` | not served | a branch update path on the mirror |
| `GET repos/{r}/commits/{sha}/pulls` | not served | an index from commit to its pull requests |

## Issues

| Endpoint or command | Status | What would make it served |
| --- | --- | --- |
| `gh issue list` | not served | a GitHub-shaped issue store (#52) |
| `gh issue view` | not served | a GitHub-shaped issue store (#52) |
| `gh issue create` | not served | a GitHub-shaped issue store (#52) |
| `gh issue edit` | not served | a GitHub-shaped issue store (#52) |
| `gh issue comment` | not served | a GitHub-shaped issue store (#52) |
| `gh issue close` | not served | a GitHub-shaped issue store (#52) |
| `gh label list` | not served | a label store beside the issues (#52) |
| `gh label create` | not served | a label store beside the issues (#52) |
| `GET repos/{r}/issues` | not served | a GitHub-shaped issue store (#52) |
| `GET repos/{r}/issues/{n}` | not served | a GitHub-shaped issue store (#52) |
| `GET repos/{r}/issues/{n}/comments` | not served | an issue-comment store (#52) |
| `GET repos/{r}/issues/{n}/labels` | not served | a label store beside the issues (#52) |
| `GET repos/{r}/issues/{n}/labels/{name}` | not served | a label store beside the issues (#52) |
| `GET repos/{r}/issues/{n}/timeline` | not served | an issue event history (#52) |
| `GET repos/{r}/issues/{n}/events` | not served | an issue event history (#52) |
| `GET repos/{r}/labels` | not served | a label store beside the issues (#52) |

## Checks and statuses

| Endpoint or command | Status | What would make it served |
| --- | --- | --- |
| `GET repos/{r}/commits/{sha}/check-runs` | not served | mek's own run and check results served over HTTP |
| `GET repos/{r}/commits/{sha}/status` | not served | a combined status computed from mek's checks |
| `GET repos/{r}/commits/{sha}/statuses` | not served | mek's own status results served over HTTP |
| `GET repos/{r}/branches/{b}` | not served | a branch mirror (#51) |
| `GET repos/{r}/branches/{b}/protection` | not served | branch-protection rules stored and served |
| `GET repos/{r}/branches/{b}/protection/required_status_checks` | not served | branch-protection rules stored and served |
| `GET repos/{r}/rulesets` | not served | repository rulesets stored and served |
| `GET repos/{r}/rules/branches/{b}` | not served | repository rulesets evaluated for a branch |
| `GET repos/{r}/compare/{a}...{b}` | not served | a git data mirror holding both refs (#51) |

## Runs

| Endpoint or command | Status | What would make it served |
| --- | --- | --- |
| `gh run list` | not served | mek's runs exposed with GitHub-shaped run ids |
| `gh run view` | not served | mek's runs exposed with jobs and logs |
| `gh run rerun` | not served | a rerun path over mek's runs |
| `gh run cancel` | not served | a cancel path over mek's runs |
| `GET repos/{r}/actions/runs` | not served | mek's runs exposed with GitHub-shaped run ids |
| `GET repos/{r}/actions/runs/{id}` | not served | mek's runs exposed with jobs and logs |
| `GET repos/{r}/actions/jobs/{id}/logs` | not served | mek's job logs served over HTTP |
| `POST repos/{r}/dispatches` | not served | a repository_dispatch path into mek's pipeline trigger |

## Contents and git data

| Endpoint or command | Status | What would make it served |
| --- | --- | --- |
| `GET repos/{r}/contents/{path}` | not served | a git data mirror of the repository (#51) |
| `GET repos/{r}/git/matching-refs/tags/` | not served | a git data mirror holding refs (#51) |
| `GET repos/{r}/git/trees/{ref}?recursive=1` | not served | a git data mirror holding trees (#51) |
| `GET repos/{r}/commits/{sha}` | not served | a git data mirror holding commits (#51) |
| `GET repos/{r}` | not served | a repository record in the mirror (#51) |
| `gh repo view` | not served | a repository record in the mirror (#51) |

## GraphQL

| Endpoint or command | Status | What would make it served |
| --- | --- | --- |
| `POST /graphql` | not served | a GraphQL schema over the REST stores |
| `gh api graphql` (query `repository`, `viewer`, `pullRequest`) | not served | a GraphQL schema over the REST stores |
| `repository(owner, name)` | not served | a GraphQL schema over the REST stores |
| `pullRequest(number)` with `reviewThreads` | not served | a GraphQL schema over the pull-request and review stores |
| `pullRequest(number)` with `closingIssuesReferences` | not served | a GraphQL schema over pull requests and issues |
| `pullRequest(number)` with `statusCheckRollup` | not served | a GraphQL schema over mek's check results |
| `pullRequest(number)` with `mergeStateStatus` | not served | a GraphQL schema over pull requests and required checks |
| `pullRequest(number)` with `autoMergeRequest` | not served | an auto-merge store and write path |
| mutation `resolveReviewThread` | not served | a review-thread store and write path |
| mutation `enablePullRequestAutoMerge` | not served | an auto-merge store and write path |
| `viewer` | not served | a mek identity or session layer |
| `GET /user` | not served | a mek identity or session layer |
| `GET /rate_limit` | not served | an API rate limiter exposed at that endpoint |

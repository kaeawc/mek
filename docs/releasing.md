# How the tinkworks tools release

Every tinkworks tool releases the newest commit of `main` whose own CI passed, as it is, and only then raises
`main` to the next version. mek links several of these tools as crates ([design.md](design.md)). mek itself
releases nothing: its release machinery was cut from the template ([template.md](template.md)).

The design is [rust-build#255](https://github.com/tinkworks/rust-build/issues/255).
[release-plan](https://github.com/tinkworks/release-plan) makes its decisions
([#46](https://github.com/tinkworks/release-plan/issues/46),
[#47](https://github.com/tinkworks/release-plan/pull/47),
[#49](https://github.com/tinkworks/release-plan/pull/49)), and the rust-build template's `release.yml` calls
it ([rust-build#258](https://github.com/tinkworks/rust-build/pull/258)). Each tool's `RELEASING.md` is the
manual: what a release does, and what to do when one fails. This page says why it works this way.

The tools moved to it on 2026-12-14: [release-plan#52](https://github.com/tinkworks/release-plan/pull/52),
[one-unit#39](https://github.com/tinkworks/one-unit/pull/39),
[ci-verdict#42](https://github.com/tinkworks/ci-verdict/pull/42),
[repo-rules#29](https://github.com/tinkworks/repo-rules/pull/29),
[lock-rules#54](https://github.com/tinkworks/lock-rules/pull/54) and
[ci-setup#38](https://github.com/tinkworks/ci-setup/pull/38).

```mermaid
gitGraph
    commit id: "c0 green" type: HIGHLIGHT
    commit id: "c1 green" type: HIGHLIGHT
    commit id: "c2 cancelled" type: NORMAL
    commit id: "c3 green" type: HIGHLIGHT
    commit id: "c4 green" type: HIGHLIGHT
    commit id: "c5 C green" type: HIGHLIGHT tag: "v0.4.0"
    branch release-in-progress
    checkout main
    commit id: "c6 red" type: REVERSE
    commit id: "c7 cancelled" type: NORMAL
    commit id: "c8 red" type: REVERSE
    commit id: "c9 red" type: REVERSE
    commit id: "c10 tip red" type: REVERSE tag: "C is 5 behind the tip, limit 10"
    checkout release-in-progress
    commit id: "lock: child of C, names the run" type: NORMAL
    checkout main
    commit id: "bump 0.4.1" type: NORMAL
```

Key: a square (`HIGHLIGHT`) is green, a crossed circle (`REVERSE`) red, a plain circle (`NORMAL`) cancelled,
pending or not a CI result. gitGraph colors branches, not commits, so each id names its state too.

A release picks C, the newest commit on `main` whose own CI passed, five commits behind a red tip and inside
the limit of 10. It tags exactly that tree, publishes, and only then brings the version and changelog back
to `main` in a pull request. A red `main` never blocks it, and one lock keeps it to one release per
repository. The first proposal drew the lock as the branch `release-in-progress` at C itself; it is now a
commit of its own on that branch, a child of C (F2 below).

| Figure | What it counts | Source |
| --- | --- | --- |
| 129 of 148 | green push runs of `ci.yml` on rust-build's `main` | `gh run list`, 2026-12-14 |
| 15 | runs cancelled by a newer push: no evidence of their own | the same 148 runs |
| 1 | release at a time per repository | a lock ref that can't be created twice |

## Why not release whatever `main` is

Before, a release was whatever merged to `main` with a new version. It waited for a green `main`, and the
tagged commit was a version-bump commit that CI never ran on its own.

Now the release assumes `main` may be red at any moment. It takes a commit only on evidence at that commit:

- **Its own run.** The `ci` run of the push that made the commit, at exactly that SHA, latest attempt.
- **Not a later run.** A later green run proves the later tree, not this one.
- **Not a cancelled run.** `main`'s CI coalesces: a newer push replaces a pending run, so some commits are
  never checked alone.
- **Not a run started by hand.** A `workflow_dispatch` run is filed under the branch's tip.
- **Not a pull request's run.** In rust-build, pull requests skip features, integration, coverage and
  build, so a pull request's green alone isn't enough.

The first proposal asked for green runs of every post-merge workflow at C: `ci`, `hosts`, `web` and `miri`.
`release-plan pick` reads only the `ci` push run.

How often a commit has its own green run, on rust-build's `main`:

```mermaid
xychart-beta
    title "Last 148 push runs of ci.yml on rust-build main"
    x-axis ["Success", "Cancelled (coalesced)", "Failure"]
    y-axis "Runs" 0 --> 150
    bar [129, 15, 4]
```

| Outcome | Runs |
| --- | --- |
| Success | 129 |
| Cancelled (coalesced) | 15 |
| Failure | 4 |

Read with `gh run list` on tinkworks/rust-build on 2026-12-14: the last 148 push runs of `ci.yml` on `main`.

### Walk back, not tip only

There are two ways to treat a red tip:

- **Walk back, chosen:** release C, the newest green commit, if it is within the limit. The release notes
  list the pull requests left out.
- **Tip only:** never fall back. Run the full CI at the tip and release only if it passes. Simpler, but a red
  `main` stalls releases.

Either way a tip whose runs are still pending means wait, not fall back.

These worked examples follow the first proposal's rules. Commits c0 to c11 run from oldest to the tip, one
every 2 hours. By default c0, c1, c3, c4 and c5 are green, c2 and c7 cancelled, and c6 and c8 to c11 red. The
limit is 10 commits or 24 hours behind the tip.

| Case | Changed from the default | Answer |
| --- | --- | --- |
| Default, walk back | nothing | Release c5: 6 commits, 12 hours behind the tip. Left out: c6–c11. |
| C's run was cancelled | c5 cancelled | Release c4: 7 commits, 14 hours behind. Left out: c5–c11. |
| Green tip | c11 green | Release c11: it is the tip. |
| Pending tip | c11 pending | Wait: falling back now could skip a commit about to be green. |
| Too old | at most 5 commits behind | Refuse: c5 is 6 commits, 12 hours behind. Fix `main`, or override. |
| Too old | at most 10 hours behind | Refuse, for the same 6 commits and 12 hours. |
| No green | c0, c1, c3, c4 and c5 red | No commit has its own green run. Run the full CI at the tip. |
| Tip only | tip only | Run the full CI at c11: release it if that passes, else wait for a fixed `main`. |
| Tip only, green tip | tip only, c11 green | Release c11, the tip: its own runs are green. |

`release-plan pick` differs from these in three ways: it counts the hours between real commits, it waits at
most 45 minutes for a pending tip and then refuses, and with nothing green inside the limits it refuses.

## The flow

1. **`main` always carries the next version:** the one the next release will have. A pull request that breaks
   something a caller relies on raises the version itself; the bump keeps a version that is already higher.
2. **A dispatch picks C.** Nothing else starts a release: a merged version change no longer does, or the bump
   pull request would start the next one. `release-plan pick` walks back from the tip to C, the newest commit
   whose own `ci` push run passed.
   - If the tip's run hasn't finished, it waits, up to 45 minutes, then refuses.
   - It refuses a C more than 10 commits or 24 hours behind the tip, unless the dispatch gives `override` with
     a reason. The repository variables `RELEASE_MAX_COMMITS` and `RELEASE_MAX_HOURS` change the limits.
   - With `require` and a SHA, such as a security fix, it refuses a C that doesn't contain it.
   - C's version must be above every tag.
   - The release notes list the merges after C that are left out.
3. **It takes the release lock:** the branch `release-in-progress`, on a commit of its own, a child of C whose
   message names the run. Creating it fails if it exists, so one release runs at a time. Every later job first
   checks that its run still holds the lock. Cleanup deletes the lock by compare-and-set, only if the ref is
   still the lock commit (GraphQL `updateRefs` with `beforeOid`). Under the lock, `pick` checks C again
   against the tags as they are then.
4. **It tags C as it is,** `v<version>`, with an annotated tag whose message is `release: run <id>`. On GitHub
   a job can push a tag and still fail, so only the tag says which run released a version. Tags never move: a
   release that fails after its tag is finished by a re-run, and a bad release takes the next version.
5. **It publishes:** the GitHub release, then crates.io.
6. **A bump pull request raises `main` to the next patch.** It is written on `main`'s tip as it is then, from
   the branch `release-bump`, and opened with the GitHub App's token, because checks don't run on a pull
   request opened with the workflow's own token. `release-plan bump` sets the version to the higher of
   `main`'s and the released version's next patch. Its `ci` first runs the `scope` job: `release-plan scope`,
   from `main`'s pinned release-plan, says whether the diff moves nothing but versions. If it does, the other
   jobs skip, so the bump merges while `main` is red. Anything else in the diff gets a full CI run. The lock
   stays until `main` carries a version above the released one; the next dispatch then deletes it.

A tool with an action, ci-setup, tags C's pinning child instead of C: C with only `binary.json` changed, since
the binary's checksums can't be in the tree they are built from. Its bump pull request copies the tag's
`binary.json`, and `scope` allows only that copy.

```mermaid
flowchart TD
    D[Dispatch Release] --> L0{A lock is there?}
    L0 -- yes --> LA[release-plan lock: delete it, finish that release, or refuse]
    L0 -- no --> P{release-plan pick}
    LA -- deleted --> P
    P -- tip still running --> W[Wait, up to 45 minutes]
    W -- still running --> P
    W -- 45 minutes passed --> RT[Refuse; an override doesn't help]
    P -- nothing green within 10 commits or 24 hours --> R[Refuse, unless override with a reason]
    P -- C found --> K[Create release-in-progress, a child of C naming the run]
    K -- it exists --> R2[Refuse: another release holds the lock]
    K -- created --> C2{pick again under the lock}
    C2 -- a newer release went out --> U[Delete own lock by compare-and-set, stop]
    C2 -- C still good --> B[Build]
    B --> T[Annotated tag on C: release: run id]
    T --> G[GitHub release, then crates.io]
    G --> BP[Bump PR on main's tip: max of main, released + patch]
    BP --> S{scope: only versions?}
    S -- yes --> M[Merges while main is red]
    S -- no --> F[Full CI run]
    M --> X[Next dispatch sees main past the release and deletes the lock]
```

### The run as first proposed

The first proposal had the same six steps. Where the model check below changed them, the final design is the
one above:

1. **Dispatch `Release`,** by hand or by an agent, with no version: it is the one on `main`. Unchanged.
2. **Pick C,** walking back from the tip. A pending tip means wait; nothing green within 10 commits or 24
   hours means stop, or continue with an override and a written reason. Now the wait ends after 45 minutes,
   only the `ci` run counts, and C's version must be above every tag (F6).
3. **Take the lock:** create `release-in-progress` at C, which also keeps C from being pruned. If the branch
   exists, another release is running: stop rather than queue. Now the lock is a child of C naming the run,
   still keeping C reachable, deleted only by its own run and by compare-and-set (F2), and a stale one is
   cleared or its run finished (F3).
4. **Build, tag and publish C:** binaries for each target, the `vX.Y.Z` tag on C, the GitHub release with
   `--verify-tag`, then crates.io. The notes come from the `changelog.d` fragments in C's tree and list the
   pull requests after C that are left out. A failure before the tag deletes the lock and nothing is out;
   after the tag, re-run the failed jobs. Now the tag is annotated with its run, and "before the tag" means
   that version has no tag yet (F4).
5. **Open the bump pull request** from the lock branch, with the App token so its checks run: raise `main`
   to the next patch, fold exactly the fragments C had into `CHANGELOG.md`, and delete them. Fragments added
   after C stay for the next release. Now it is written on `main`'s tip from `release-bump`, written again
   when `main` moves, and keeps a higher version already on `main` (F1).
6. **Merge it when `ci` is green,** squashed as the rulesets require, and GitHub deletes the lock branch on
   merge. Now `scope` lets it merge while `main` is red (F5), and the lock stays until `main` carries a
   version above the released one; the next dispatch deletes it.

## The options considered

The tag goes first, so the tagged tree must already say its version: crates.io publishes that tree and the
binaries print that number. The bump commit comes after the tag, so something has to give. The design
compared where the version could come from.

### Option 1, chosen: `main` carries the next version

```mermaid
gitGraph
    commit id: "c1 green, 0.4.0" type: HIGHLIGHT
    commit id: "c2 green, 0.4.0" type: HIGHLIGHT
    commit id: "C green, 0.4.0, tested" type: HIGHLIGHT tag: "v0.4.0"
    commit id: "c4 red" type: REVERSE
    commit id: "bump PR to 0.4.1" type: NORMAL
```

Key: square green, crossed red, plain not a CI result. `Cargo.toml` on `main` already says 0.4.0 before the
release, so there is no commit between test and tag.

- For: the tag is exactly what CI tested, and crates.io gets the same tree.
- For: after the tag, the bump pull request touches only the version line and the changelog.
- Against: the next number is chosen early. A breaking pull request raises it to 0.5.0 itself; release-plan
  or semver-checks can require that.
- Against: builds from `main` print a number not yet released. The design has `--version` print the git SHA
  too.

### Option 2: tag a version-only child

What ci-setup's pinning commit does. Before, too, the tagged commit was a version-bump commit CI never ran
on its own.

```mermaid
gitGraph
    commit id: "c1 green" type: HIGHLIGHT
    commit id: "C green, tested" type: HIGHLIGHT
    branch version-child
    commit id: "C + version line" type: NORMAL tag: "v0.4.0"
    checkout main
    commit id: "c3 red" type: REVERSE
    commit id: "c4 red" type: REVERSE
    commit id: "bump PR copies the version" type: NORMAL
```

Key: as above. One untested line sits between test and tag.

- For: the version is chosen at release time, from what changed.
- For: already built and working in ci-setup (0.3.2, on 2026-12-14).
- Against: the tag isn't the tested commit. It needs a mechanical check that only the version lines differ.
- Against: the release builds and checks a tree CI never ran, or runs CI on it again.

ci-setup still tags its pinning child, for the checksums only (see the flow above); every other tool takes
option 1.

### Option 3: the version written at build

```mermaid
gitGraph
    commit id: "c1 green, dev" type: HIGHLIGHT
    commit id: "C green, dev" type: HIGHLIGHT tag: "v0.4.0"
    branch build
    commit id: "CI sets 0.4.0, packs" type: NORMAL
    checkout main
    commit id: "c3 red" type: REVERSE
    commit id: "c4 red" type: REVERSE
```

Key: as above. `Cargo.toml` on `main` always says `0.0.0-dev` ("dev"). The `build` commit is never
pushed, so there is nothing to merge back, and the crate's source isn't the tag's.

- For: no version commits and no bump pull request, though the changelog still needs one.
- Against: the published crate differs from the tagged tree, and `cargo install --git` shows the
  placeholder.
- Against: fragile across workspaces and `Cargo.lock`, and semver tools lose the old version.

### Release branches merged back

```mermaid
gitGraph
    commit id: "c1 green" type: HIGHLIGHT
    branch release-0.4
    commit id: "0.4.0" type: NORMAL tag: "v0.4.0"
    checkout main
    commit id: "c2 green" type: HIGHLIGHT
    commit id: "squash, a new commit" type: NORMAL
```

Key: as above. `main` takes squash merges with a linear history, so a tagged commit on another branch can
never come back into `main` as itself: the squash is a new commit. With option 1, C is already on `main`.
The first proposal didn't draw this option.

### How far the tagged tree is from the tested tree

| Option | Distance |
| --- | --- |
| 1. Next version on `main` | 0 |
| 2. Version-only child | 3 lines |
| 3. Written at build | the build |

The lines are those a one-crate tool changes: `Cargo.toml`, `Cargo.lock` and the README pin. Option 3
changes the tree inside the build, where no one reviews it.

## What GitHub decides for us

- **Squash and linear history on `main`.** The tagged commit can never be merged back into `main` as itself.
  Option 1 avoids needing to: C is already on `main`.
- **`GITHUB_TOKEN` starts nothing.** A pull request or push made with it runs no checks, so the bump pull
  request needs the App token, as rust-build's `ci-refresh.yml` already does.
- **A concurrency group drops runs.** It keeps one running and one pending, and a newer pending run silently
  replaces the older. That is why the lock is a ref, not a group.
- **Tags are immutable.** The tag ruleset refuses moving or deleting one. A failed release after its tag is
  finished by a re-run, and a bad one is fixed by the next version, never by retagging.

## The decision

Option 1, with walk-back to C and a limit of 10 commits or 24 hours, overridable with a reason. It was built
in rust-build's template first ([rust-build#258](https://github.com/tinkworks/rust-build/pull/258)), then
copied to every tool, as each tool's `RELEASING.md` requires. The first proposal named the template's
`.claude/skills/new-tool/release/` as its place. The model check below then changed it in six places, F1
to F6.

## How it was vetted

**A model of the design.** An adversarial review came first. Then an exhaustive model of the release, a
breadth-first search in Python over about 1.1 million states, broke every invariant of the design as first
written. It covered two feature pull requests, one raising the version, two dispatches, every CI outcome, a
job failure, a cancel or a dead runner at every step, and one re-run by a person. The invariants:

- every tag is on a commit whose own CI passed, or its pinning child;
- one release past the lock at a time;
- no version tagged twice, and tags only rise;
- `main`'s version never goes down, or back to a released one;
- each changelog fragment ships exactly once;
- the lock is always released.

Six changes made all of them hold, and each one is needed ([the comment on
rust-build#255](https://github.com/tinkworks/rust-build/issues/255)):

- **F1, the bump pull request:** written against `main`'s tip on its own branch, not the lock, and written
  again whenever `main` moves. Its version is the higher of `main`'s and the released version's next patch, so
  a pull request that raised `main` after C keeps its version.
- **F2, owning the lock:** the lock is a child of C naming the run. Every job after the lock checks that its
  run still owns it, and cleanup deletes only its own lock, by compare-and-set.
- **F3, a stale lock:** a dispatch that finds a finished run's lock re-runs that run's failed jobs if it has a
  tag, instead of releasing the version again. A run still going is never treated as finished. Without a
  tag, the comment on #255 had the dispatch refuse; release-plan (`src/lock.rs`) instead deletes the lock,
  then picks and releases as usual.
- **F4, the tag step:** "before the tag" means `v<version>` doesn't exist yet, not that the tag job failed.
  The run's own tag at C counts as done, so a re-run finishes.
- **F5, the bump's check:** the bump pull request's required `ci` judges only its own diff, so a red `main`
  can't hold the lock.
- **F6, the check under the lock:** C's version must be above the highest tag, not just untagged.

The same comment lists what the model didn't cover: the 10-commit and 24-hour limits and the override, a
partial crates.io publish, and more than two releases or pull requests.

**A model test of the code.** release-plan's `pick`, `lock` and `bump` are a state machine, so `src/model.rs`
drives them through 20,000 seeded random sequences: merges, some raising the version, dispatches, CI results,
job failures, dead runners, re-runs by hand and bump merges. After every step it checks the invariants. Each
sequence ends in a hostile world, with `main` kept red, and the lock must still be freed and every tag
published. It caught two bugs, both fixed in
[release-plan#49](https://github.com/tinkworks/release-plan/pull/49):

- **Tag ownership.** A run whose pick was stale locked a C another run had already released, then died in its
  check. The next dispatch, seeing C's tag, re-ran its failed jobs, and the resumed run took the other run's
  tag for its own and published the same version again. A run now counts a tag as its own only when the tag
  names it, which is why release tags are annotated with the run.
- **Cleanup.** A failed job deleted its run's lock even when the run had already pushed its tag, which could
  strand a tagged release that nobody finishes. Cleanup now deletes the lock only when `release-plan lock`
  would tell another run to delete it, and a tag that names the run keeps the lock.

The test was itself tested: deliberately broken versions of `lock`, `pick` and `bump` each fail it.

## Before the first release in each tool

The owner does these once per tool; the tool's `RELEASING.md` has the full list.

- **The GitHub App:** install it on the repository with contents and pull requests write.
- **Its secrets:** `GH_APP_ID` and `GH_APP_PRIVATE_KEY`. Without them a release fails in its first job, before
  it takes the lock.
- **Branch cleanup:** turn on "Automatically delete head branches", so `release-bump` goes when its pull
  request merges.

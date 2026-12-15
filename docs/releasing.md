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

<!-- owner diagram link: TBD (#87) -->

## Why not release whatever `main` is

Before, a release was whatever merged to `main` with a new version. It waited for a green `main`, and the
tagged commit was a version-bump commit that CI never ran on its own.

Now the release assumes `main` may be red at any moment. It takes a commit only on evidence at that commit:

- **Its own run.** The `ci` run of the push that made the commit, at exactly that SHA, latest attempt.
- **Not a later run.** A later green run proves the later tree, not this one.
- **Not a cancelled run.** `main`'s CI coalesces: a newer push replaces a pending run, so some commits are
  never checked alone.
- **Not a run started by hand.** A `workflow_dispatch` run is filed under the branch's tip.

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
    W -- 45 minutes passed --> R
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

## The options considered

The tag goes first, so the tagged tree must already say its version: crates.io publishes that tree and the
binaries print that number. The design compared where the version could come from:

- **Option 1, chosen: `main` carries the next version.** Tag the green commit as it is, then bump. The tag is
  exactly what CI tested, crates.io gets the same tree, and the bump pull request touches only versions and
  the changelog. The costs: the next number is chosen early, so a breaking pull request has to raise it
  itself, and builds from `main` print a version that isn't released yet; the design has `--version` print the
  git SHA too.
- **A version commit made at release time.** Tag a child of the tested commit that changes only the version,
  as ci-setup's pinning commit does. Before, too, the tagged commit was a version-bump commit CI never ran on
  its own. The version is chosen at release time, but the tag isn't the tested commit. It needs a mechanical
  check that only versions differ, and the release builds a tree CI never ran, or runs CI on it again.
- **Release branches merged back.** `main` takes squash merges with a linear history, so a tagged commit on
  another branch can never come back into `main` as itself. With option 1, C is already on `main`.
- **The version written at build time.** `main` keeps a placeholder and CI sets the version before packaging.
  No version commits, but the published crate differs from the tagged tree, `cargo install --git` shows the
  placeholder, and it is fragile across workspaces and `Cargo.lock`.

```mermaid
flowchart LR
    subgraph O1["Option 1, chosen: main carries the next version"]
        A1[C, green] -->|tag v0.4.0 on C| A2[tag = tested tree]
        A1 --> A3[bump PR to 0.4.1]
    end
    subgraph O2["A version commit at release time"]
        B1[C, green] --> B2[child: version lines only]
        B2 -->|tag v0.4.0| B3[tag = a tree CI never ran]
    end
    subgraph O3["A release branch merged back"]
        C1[release branch, tagged] -.->|squash, linear history| C2[never back on main as itself]
    end
    subgraph O4["The version written at build"]
        D1[C, version 0.0.0-dev] -->|CI sets 0.4.0| D2[published crate differs from the tag]
    end
```

Two smaller choices sit inside option 1:

- **Walk back, not tip only.** Releasing only a green tip is simpler, but then a red `main` stalls releases.
  Both wait for a tip whose run is still going.
- **A branch as the lock, not a concurrency group.** A concurrency group keeps one run going and one pending,
  and a newer pending run silently replaces the older one.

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
- **F3, a stale lock:** a dispatch that finds a finished run's lock deletes it if there is no tag, then picks
  and releases as usual; if there is a tag, it re-runs that run's failed jobs instead of releasing the version
  again. A run still going is never
  treated as finished.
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

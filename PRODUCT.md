# Product

The product context for mek's interface, in the shape [Impeccable](https://impeccable.style) reads
(`/impeccable init` writes this file; this one was written by hand first). A proposal until the owner
says otherwise. What mek is and what was decided: [docs/design.md](docs/design.md),
[docs/platform.md](docs/platform.md).

## What mek is, to the people who use it

mek answers one question for every change: may this merge? It answers from what it already knows when
it can, runs the rest, and says why in a sentence.

## Primary persona: the agent operator

Every surface is designed for this person first. Others come later (below).

**Who.** A developer who runs agents (waaagh, Hive, GitHub's) that open most of the changes in their
repositories. They are away for hours at a time. They wrote few of the lines and can't read them all;
they decide what to trust.

**Alone or on a team.** Many operators are solo developers with no second person to review: they count
on themselves, their own agents, or a review service such as CodeRabbit. mek must work as well for
them as for a team ([Review](#review)).

**How many.** It depends on the plan, from a free tier with a few repositories and one worker to paid
plans with as much concurrency as they buy. The same screens serve ten open changes and hundreds: what
needs the operator stays on top, and the rest groups by repository, state and agent.

**What they hire mek for.** To merge what is right without looking, and to show them only what needs
them. mek's verdict replaces reading every diff and watching every CI run.

**The moments that matter, in order of how often they happen:**

1. **Coming back.** "What happened while I was away?" What merged, what is red and why, what waits on
   me. One screen, newest decision first, read in under a minute.
2. **A red change.** Which check, which line, and whose problem: the change, main, or mek. What happens
   next without me (the agent fixes forward) and whether I need to act.
3. **Main went red.** Which merge broke it, the issue mek opened, and that merging goes on.
4. **Waiting on me.** An approval the repository's settings ask for, or a blocking review finding the
   agent disputes. These reach the operator wherever they are ([Notifications](#notifications));
   nothing else interrupts them.
5. **Money.** What this month cost and what it will cost at this pace, item by item: concurrency, and
   each cost mek passes on (machines, cache, storage). What reuse saved, what the same work would have
   cost on GitHub, and what happens at the limit, before it happens.

**What earns trust.** The verdict is right. Every answer says where it came from: ran, reused from
which result, deferred to GitHub's runners, over the limit, quarantined. Numbers are true and say when
they were measured. Progress shown is real progress.

**What breaks it.** A red with no reason. A green that was wrong. A wait with nothing to look at. A
setting whose source can't be found. Agent text styled as if a person wrote it. A surprise bill.

**Performance.** One second from `git push` to the final verdict is the promise. Every screen opens
from what mek already knows; nothing the operator asks for waits on GitHub's API when mek has the
answer.

## Where they meet mek

- **The check on GitHub.** The `mek` check's title and text: the first thing most operators read.
  Mode: Read, short.
- **The command line and MCP.** `mek pr checks`, `mek run why`; the same answers for agents. Its
  commands mimic `gh`'s, so what an operator or agent knows of `gh` works on `mek`.
- **The app, on the web and the desktop, built with Rune.** The triage queue for "coming back", a
  change's verdict, main's history, money. Mode: Operate. The web app on a laptop and the desktop app
  come first and have the same features: nothing exists in one and not the other. Each may add what
  its platform does natively (notifications, a menu bar, keyboard shortcuts), never a feature.
- **Mobile, last.** For "waiting on me" and "main went red" first, when the operator is away from a
  laptop.

## Notifications

**One inbox, on mek's server.** Everything that may need the operator lands there, and every device
reads the same one: web, desktop, mobile, the command line. Read and done are kept on the server, so
acting on an item anywhere clears it everywhere.

**Few interruptions.** The inbox holds everything; a notification goes out only for an item that is
important and that the person can act on now:

- a decision only they can make (an approval, a disputed blocking finding);
- something they own broke and is not being handled (main red with no fix under way);
- money about to reach a limit.

Each says what happened, what to do, and opens straight to it. Anything else waits in the inbox. A
notification that turned out to need nothing is a bug in this rule.

**Routing with tot.** tot's decision models sort each item: how important it is, whether it can be
acted on now, who should get it (the person, a teammate, or their agent), which items are one event
seen twice, and which to group. Rules come first and a model can't override them: the three kinds above
always reach their person, and a stranger's words never reach an agent. Where a model is unsure, the
item goes to the inbox without a notification. Every routed item says why it was routed ("notified:
you approve changes to `deploy.yml`"), and the person can answer "didn't need me" or "should have told
me"; those answers are how the models are judged and improved.

**Channels.** Desktop and browser notifications. Optionally email, Slack, Discord and Microsoft Teams,
chosen per person; the inbox stays the source and a channel only carries the item to it.

**Delegated to an agent.** An operator can hand a kind of item to their agent through an integration
(Hive, for example). The agent gets it through mek's API, acts under its grant, and its action is
recorded as "agent X, for user Y, under grant Z". The operator sees what was handed off and what the
agent did, shown as agent text, and can take any item back. mek runs no agent itself; it only delivers.
Items carrying a stranger's words never go to an agent.

## Review

The operator reads few changes: agents and tests review, and the operator steps in where policy says
a person must, or where they choose to (security, networking, billing). GitHub makes the author pick
the unit of review; in mek the **reviewer** picks it.

**Approvals attach to content.** An approval covers hunks, symbols, files, a change request or several,
named by content hash. It survives a rebase that leaves that content alone and goes stale when the
content changes. A change merges when all its content is covered, by people, agents or tests, as the
repository's rules allow for each part.

**Zoom.** One review view, at any scope: a hunk, a symbol, a file, a component, a change request, a
stack as one net diff, a whole area. Lenses regroup the same content: by change request, by component,
by concern (everything touching billing across all open work), since I last looked, after merge.
Mechanical changes (renames, moves, formatting, generated files) fold into one verified line, so a
change of thousands of lines shows the few that matter. Each changed line shows the tests that run it.

**Landing part of a change.** Approving part of a change can land that part: mek builds it on main,
runs the pipeline and merges it if green, and the rest stays open. A repository can instead say that a
partial approval only counts toward the whole, and who must approve the rest.

**Policy first, then tot.** Deterministic rules, never a model, recognize high-risk code: billing,
security, personal data, legal liability, network routing, and whatever else a repository adds. A match
skips every model and requires people: one, or more where the rule says. Each match names its rule.
Only content no rule matched goes to tot, which decides, from evals of past and present reviews,
whether agents' reviews and tests are enough. tot is pushed as far as it goes before anything larger
is considered.

**tot's bar.** tot runs in shadow mode first: it recommends, while agents and people still decide, and
the gap between them is measured. Its decision counts only once, on changes it has not seen, it agrees
with upheld human decisions at least as often as an agent reviewer does, and has missed nothing that
later broke main. Labels come from the repository's history: findings upheld or dismissed, reverts,
merges that broke main, and the owner's own decisions.

**What policy matches.** Rules match four signals: paths, dependencies (a payments SDK, auth and
crypto crates), config files (hosting, routing), and type markers such as a personal-data wrapper,
followed into any code that touches the value. Types survive moves and refactors; paths are the quick
start. The repository's policy names who approves changes to the policy itself; where it says nothing,
the tenant admin's setting decides.

**Solo developers.** A rule cannot require more people than the repository has who can approve: mek
refuses that rule and says why. On a solo repository, the developer's own approval, made with their
credential, is the human approval.

**When approved content changes.** An approval stays on every hunk whose content is unchanged, so a
clean rebase keeps all of it. Only changed hunks need review again, shown as "since your last look".

**Landing a part.** mek builds main plus only the approved part and runs the full pipeline on it. If the
part does not build or pass alone, mek names the unapproved hunks it depends on.

### The review screen

- **First, what needs you.** Opening a change shows only what is the reviewer's to decide: policy
  matches waiting on them, unresolved blocking findings, changed lines nothing covers. Covered content
  is folded; the diff is one step in.
- **Findings look like what they are.** Agent and review-service findings have their own style and name
  their source (which agent, under whose grant). The same finding from several sources is one finding
  listing all of them. Human comments look like comments.
- **Zoom by breadcrumb and keyboard.** A breadcrumb shows the scope (stack › change › component ›
  file); keys zoom in and out and switch lenses. Approve applies to exactly the scope shown. Web and
  desktop behave the same.
- **Tests in the gutter.** Each line is marked covered, covered with mutants killed, or uncovered; a
  hover or key lists the tests that ran it and their results.
- **Presence without noise.** Reviewers see who has which scope open and who claimed which part, and
  can follow a partner's view to pair. No live cursors.
- **Mechanical changes fold only when verified.** A rename, format or regenerated file folds to one
  line only if mek re-derives it exactly; anything it can't reproduce stays open.

## CI

- **Verdict and why, first.** A change's CI opens on one line: passed, failed or running, and why
  ("3 jobs reused from abc123, 2 ran, lint failed"). Below it only failing and running jobs; passed and
  reused ones fold into a count.
- **Reuse shows its proof.** A reused job names the run and commit it came from and, expanded, the input
  hashes that matched.
- **Failures come with their cause.** The failing lines (test, assertion, compiler error) sit at the top,
  with the changed lines they point to and whether the same job fails on main. The full log is one step
  away.
- **Flaky is named, never hidden.** A test is called flaky only with evidence: it passed and failed on
  the same inputs. A flaky failure stays red with that evidence beside it; mek never retries it to
  green. Each repository has a list of flaky tests with owners.
- **Across a repository: main, then the queue.** Is main green; if red, which merge broke it and who is
  on it. Then running and waiting jobs, machines in use against the plan's limit, and this month's spend.
  Trends in duration, reuse and flakes are one step away.
- **Cost on every job.** Each job shows its machine time and price; each change shows its total, what
  reuse saved, and what the same run would cost on GitHub's runners.
- **The pipeline has its own page,** rendered from `mek/pull-request.js`: jobs, dependencies and each
  job's inputs, and for a given change which jobs were skipped and why. The graph lives there, not on
  every run.

## Billing

- **A base plan plus metered use,** through Stripe. The plan sets concurrency and support; machine
  time, storage and egress are metered at mek's cost times the markup.
- **At the limit, work waits.** New jobs queue until the limit is raised or the month resets; running
  jobs finish. Nothing is billed past the limit. Billing admins are told at 80% and at the limit.
- **Raising it.** A billing admin raises the limit from the notification, the CLI or the app, and queued
  jobs start at once. An agent may request a raise, which reaches a billing admin's inbox; it can never
  raise it itself.
- **The billing page leads with the month:** spend so far, the forecast to month end and the limit, on
  one line. Then the itemized bill by unit, then by repository, then what GitHub would have charged.
- **Cost and markup shown per unit.** Each unit shows what mek pays for it and the markup on top.
- **Limits below the tenant.** A repository and an agent's grant can each have their own limit, and
  queue at it like the tenant does, so one runaway agent can't spend the month.
- **Free tier.** Public repositories only, at most 10 per account, on Fly's smallest machine with
  concurrency 1 and the lowest queue priority. mek's operators can raise these for an account. Forks
  still never get a machine.

## Security

- **Three kinds of alert:** vulnerable dependencies (advisories matched against the lockfile), secrets
  erk finds in pushes or logs, and policy drift (a high-risk rule removed, a workflow gaining a secret).
  Static analysis comes later, through integrations.
- **Few interrupt.** A leaked secret always does. A vulnerability does when mek can show it is reachable
  (the vulnerable function is called), or when the advisory names no function and is high or critical.
  Everything else waits in the security list, grouped by the fix that clears it.
- **Fixes go through review.** An alert can be delegated to the operator's agent, which opens a fix
  change; mek never runs the agent. The fix is reviewed like any change, and policy still requires a
  person where it matches.
- **Private reports.** A repository can turn on a private report form, with its `SECURITY.md` shown
  first. A report opens a private advisory only the reporter and maintainers see. The reporter is a
  stranger: their words are shown as untrusted and never sent to an agent.
- **Fixes under embargo.** An advisory has a private fork whose changes run CI on mek's machines, with
  results only its members see and nothing in public checks. Publishing merges the fix, posts the
  advisory and requests an identifier.
- **A secret is never stored or shown.** A push containing one is refused before it is stored, naming
  the file and line but not the value. In a CI log the value is scrubbed before it is saved, and the
  owner is told to rotate it.

## Change requests

- **A change is a commit with a stable ID.** Each commit carries a change ID trailer; amending or
  rebasing it makes a new patchset of the same change. A branch of several commits is a stack.
- **Stacks land bottom-up.** A change lands once it is approved and green and everything below it has
  landed or is landing; the rest of the stack rebases on its own. A reviewer can approve a stack's net
  diff at once.
- **Every landing goes through the merge queue:** tested on main plus whatever is ahead, batched when
  busy, bisected when a batch fails. Main cannot go red from two merges racing.
- **A change's page leads with its state and what is left** ("needs Ana on billing/, lint red"). Then
  the description, the stack around it, and review, CI and history.
- **The description is the author's, labeled as theirs.** Below it, in a distinct style, mek adds what
  it computed: components touched, policy matches, tests added, provenance. Claims and facts never look
  alike.
- **Stale changes are surfaced, never closed for you.** After a repository's idle time, a change shows
  as stale to its owner, or the operator of the agent that wrote it, with why it is stuck. Owners can
  close in bulk.

## Issues

- **For operators and their agents.** An issue is a work item with structured fields (acceptance
  checks, blocked-by, area) that the CLI and MCP read as cleanly as people do. Outside reports arrive
  as untrusted until a maintainer accepts them.
- **Two ways to close,** chosen per repository and overridable per issue: closed when the change that
  names it lands, or closed only when its acceptance checks pass on main. By default an issue that
  names checks closes when they pass, and one without closes on landing.
- **Structure:** sub-issues, blocked-by (across a tenant's repositories too), labels and milestones.
  The default view is "ready": open, unblocked and unclaimed.
- **Claims expire.** An agent claims an issue under its grant; the claim shows who is on it and lapses
  after a set time with no pushes or updates, returning the issue to ready.
- **Import from GitHub once,** with comments, labels, milestones, sub-issues and blocked-by, and links
  back. While GitHub is primary, mek reads GitHub's issues instead of keeping its own. No two-way sync.

## Browsing and discovering code

- **A repository opens on its state, then its code:** main's health and what needs you here, then the
  file tree and README. A visitor who can't see that state gets the tree and README.
- **Precise navigation.** Go-to-definition and references come from an index built as a pipeline job
  and reused like any other, so they are exact for the commit on screen. Where there is no index, text
  search stands in and says so.
- **Overlays are on by default:** coverage from main's latest run, blame with provenance (proven agent
  or unaccounted), owners and the policy rules that match the file, and open changes that touch it.
  Each can be turned off.
- **Search covers every repository you can read,** on main by default and any ref on request. tot
  decides when to widen a search to public code, and also runs a small public search alongside in
  case it finds something relevant; public results are labeled apart from yours.
- **Discovery is an experiment.** Your repositories first, ordered by what needs you; public ones by
  search; an explore page with trending and topics; and tot's suggestions of related repositories. All
  are built and measured before any is chosen.
- **GitHub repositories are browsable too,** from mek's mirror of each installed repository. A private
  one is shown only to people GitHub says can read it.

## Managing repositories

- **Settings live on mek's server,** edited in the app, the CLI or the API, and every change is in an
  audit log with who made it. `mek.toml` goes away. `Mek-*` commit trailers stay as they are: a change
  can set what each setting's scope allows it to, and a fork's trailers are dropped. Each value shows
  where it came from.
- **Access:** fixed roles for people (read, write, maintain, admin, billing) at tenant or repository
  level, and agent grants scoped to repositories and actions, all checked by Cedar. For any person or
  agent, the access page shows exactly what they can do and which grant allows it.
- **Getting started is installing the App.** mek then runs the repository's pipeline, or one suggested
  from its `ci.yml`, on main straight away and shows the verdict, how long it took, and what it cost
  beside GitHub. No configuration needs writing first.
- **Removal is never instant.** A removed repository is archived read-only for 30 days, with a full
  export of its runs, reviews, issues and provenance. Restoring it in that time brings everything back;
  after that mek purges its data and says so.

**Together.** Reviewers split a change by scope, each approving their part; two can review the same
part together; one can hand the rest of a review to someone else, who sees what is covered and what
is left.

**Sources.** A review can come from the author, their own agents through mek's API, a review service
(CodeRabbit, GitHub's Copilot review, others), or a teammate. All of them land as findings in one
shape, and a blocking finding is red whichever source it came from.

**Self-review tools,** computed by mek and tot, no LLM:

- a brief of the change: files ranked by risk, public API changed, dependencies and `Cargo.lock`
  changed, workflows and settings changed, changed lines that no test ran, tests added or removed;
- the repository's own checklist (in its settings), ticked by the reviewer and kept with the change;
- optionally, a wait before the author may approve their own change, for fresh eyes. Off by default.

**Honest about who reviewed.** mek records the credential that acted: the author, agent X under
grant Z, or a review service. When a change's only review came from the credential that pushed it,
the verdict says so. It doesn't block; a solo repository's settings decide whether it may merge.

## Later personas

Named so that today's choices don't close them off; not designed for yet.

- **The agent.** Uses the MCP server and API: stable shapes, errors that say what to do next.
- **The reviewer.** A teammate reading changes agents wrote: who pushed it under which grant, which
  lines mek can prove an agent wrote and which are unaccounted, the conversation behind it, the
  review's findings. Mode: Read.
- **The outside contributor.** Comes from a fork and gets no machine; every deferred check says why and
  how trust is earned.
- **The tenant admin.** Budget, grants, settings and their sources, the audit trail. Mode: Operate.
- **The evaluator.** Deciding whether to leave GitHub Actions: mek's agreement with their `ci.yml` and
  what reuse saved, from their own repositories. Mode: Persuade.
- **The operator of mek.** Quotas, abuse, legal; separate from project powers, every action logged in
  public.

## Commitments

- Every answer explains itself in one sentence, with a link to the evidence.
- Agent text looks different from human text, everywhere.
- mek shows what it can verify, such as the credential that pushed or reviewed. What a client only
  reports is labeled as reported, never shown as fact.
- Money never surprises: the limit is shown before it is reached, and what happens at it. Every charge
  traces to the work that caused it.
- The price is honest: linear in what is used, with one markup over mek's own cost, lower than
  GitHub's ([docs/platform.md](docs/platform.md#mek)).
- Plain words. No marketing language, no exclamation marks, no filler states.
- Nothing internal is shown on a public page.

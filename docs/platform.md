# The platform: mek, waaagh, grotz, erk, reseetz and tot

What each service is, how they depend on each other, and what the owner has decided. Decided by the owner
on 2026-12-13 in one conversation; everything under **Decided** is settled, the rest is a proposal.

| | Is | Is not |
| --- | --- | --- |
| **mek** | The judge, source repository, code review, social coding place and issue tracker; the answer to how source control works when agents write much of the code. A hosted service with tenants. | An agent. mek never runs an agent of its own. |
| **waaagh** | The operator: an ambient agent orchestrator left alone for long periods to work toward goals, from a laptop, a cloud instance or a managed service, with GitHub or mek. | A place code lives or is judged. |
| **grotz** | Infrastructure: the Bazel remote cache and executor mek uses. Owned by mek's owner. | A product. |
| **erk** | The secrets scrubber, open source so it can be verified. | A guarantee. |
| **reseetz** | The proof proxy: shows that a model really said what a transcript says it said. | A scrubber. |
| **tot** | Decision models ("this or that") in Rust: classify, score, detect. | An LLM or an agent. |

## Decided

### mek

- **No agents, ever.** mek may offer an API agents use, and integrate with services that run agents (Hive,
  GitHub and others). It may run decision models (tot) that classify, score or detect; never a model that
  acts, writes code or converses.
- **CI is opinionated.** No free-form scripting to start, only built-in checks and mek's way of doing CI.
  Rust and Bazel first; other stacks may follow.
- **Bazel on grotz.** mek's checks build with Bazel, and grotz is the first and, for now, only Bazel backend.
  mek speaks only the standard remote-execution protocol (REAPI) to it, so other backends (BuildBuddy,
  NativeLink) can be added later to make a customer's migration easier.
- **Hosted, with tenants.** This replaces "one owner per install, no tenants". The free tier: sign-up with
  GitHub, 3 repositories by default (the operator can raise it at once for a big user), one CI worker at a
  time as the pool allows, and no remote cache. The paid tier gets its own grotz. A shared grotz with a cache
  per tenant may come to the free tier if there is income.
- **When mek becomes primary over GitHub** is the owner's call, asked again as features land.
- **License: FSL-1.1-ALv2** (Functional Source License, becoming Apache-2.0 after two years), the same
  for every tinkworks repository (owner, 2026-12-14).

### Provenance

- Every change says which human or agent wrote what. Line authorship comes from the agent's tool calls,
  recorded by hooks: a line an agent's edit wrote is the agent's, the rest is human.
- A change carries its inference source, the conversation that made it, gathered by plugin hooks. Only
  maintainers, collaborators and reviewers may read it.
- Where the source is multiplayer (a Slack code channel, delta.dev), review happens there, and mek links to
  it.
- Agent communication is shown clearly and differently everywhere, never as text a human is expected to read
  or have feelings about as if a person wrote it.
- **Verifiable:** the client signs the context with the user's key when it captures it, and reseetz proves
  that a model's responses came from the provider (zkTLS / TLS-notary style), with no help from the
  provider.
- **reseetz is in the path:** waaagh, and mek's CLI and MCP server, send agentic operations through it;
  mek's server checks that reseetz was in the pipe and used properly.

### Secrets

- **Redaction from the start.** erk scrubs everything before it leaves the user's machine, in waaagh and in
  mek's clients; mek's server scans everything it receives.
- **Disclaimer.** The terms of service say mek is not responsible for redaction: it is a best effort to
  detect, prevent and alert when the service receives a secret of any kind.
- **On a hit:** the client holds the upload and shows what it found. The server quarantines the content and
  alerts the owner. The quarantine keeps a reference to where the secret came from, never the secret.
- **erk** is its own open-source repository, built with everything rust-build has, tear for bug hunting and
  fuzzing, and TLA+ and Lean for formal verification. Techniques: patterns and provider key formats,
  entropy, context, tot classifiers, and matching against the user's own known secrets by keyed hashes,
  so erk never holds them in clear.

### Strangers, trust and governance

- **Trust ladder:** stranger (requests), vetted (issues), contributor (change requests), collaborator
  (review), maintainer (merge, moderate), owner. Each step up is a human decision by someone above.
- **Strangers send requests, not issues.** Requests live in separate lists and storage that agents never
  read, so they can't be prompt injection. Unlike GitHub's all-or-nothing block, this lets strangers ask
  something of a project.
- Once promoted, a user is trusted to that level, and tot models and evals check their issues and inputs,
  more closely the lower their access and as far as it is affordable across all of mek's users.
- **Vouching and reporting** in many ways, scoped to one project by default, feeding a platform-wide trust
  score that grows into human reputation.
- **Every action is attributable to a user and as reversible as possible.** Agent actions are recorded as
  "agent X, on behalf of user Y, under grant Z". The exceptions, which are irreversible: project ownership
  transfer, secret purges, legal takedowns. Any other exception needs the owner's direct approval. Each
  exception needs a second confirmation and a waiting period (configurable, with a default), which an admin
  can override to act at once.

### Operating mek

- **The operator is separate from project owners.** Operator powers (quotas, overrides, abuse, legal) and
  project powers are different permissions in one authorization model that scales to enterprise use: more
  than roles. **Decided 2026-12-15: Cedar embedded.** Cedar is a Rust crate that runs in-process, so a check
  costs microseconds and needs no service or network hop; its policies and entities model the operator/project
  split, the trust ladder and agents acting under grants. Membership and grant data stay in mek's relational
  tables and are hydrated into Cedar's entity store for each check, with a seam to move relationship checks to
  a dedicated ReBAC service later if enterprise scale needs it.
- **The admin surface is part of mek**, and its code is open like the rest; the power is in who holds the
  keys. For now the one operator signs with a private key kept in 1Password; hardware keys later.
- **Operator actions go in a public transparency log**, redacted only for legal matters.
- **Anti-abuse models:** code and training method open, the hosted instance's weights and thresholds private,
  later released after a delay. Off-the-shelf models until tot's own are ready.

#### Operator/owner split prototype

A sketch of the Cedar entities and policies hydrated from mek's tables for one check (illustrative, not
compiled):

```cedar
// Entities: User::"42" (trust: contributor), Project::"acme" (owner: User::"42"),
// Operator::"ops" (scopes: quotas, abuse, legal), Grant::"g1" (Agent::"waaagh-1" on behalf of
// User::"63", action: reviewIssue, project: acme, expires: ...).
permit (principal, action == Action::"readIssue", resource)
when { principal == resource.owner || principal in resource.contributors };

permit (principal, action == Action::"reviewIssue", resource)
when {
  principal == resource.owner
  || principal in resource.contributors
  || (principal is Agent
      && principal.on_behalf_of in resource.contributors
      && principal.has_active_grant(resource))
};

permit (principal is Operator, action in [
  Action::"setQuota", Action::"suspendProject", Action::"legalTakedown"
], resource)
when { principal.scopes.containsAll(action.required_scopes) };

// Operator power never becomes project power: an operator cannot read, review or merge a project's content.
forbid (principal is Operator, action in [
  Action::"readIssue", Action::"reviewIssue", Action::"mergeChange"
], resource);
```

Each check records its principal (user or agent with the grant on whose behalf it acts), action and
resource for the audit trail; operator actions also go to the public transparency log.

### waaagh

- Runs on a laptop or independently, with GitHub or mek. As a mek add-on: shape to be decided once mek's
  agent API exists.
- **State syncs to a waaagh cloud service** unless the user runs locally and opts out, so orchestration can
  move to the cloud or resume when a laptop dies.
- Uses erk to scrub and reseetz to prove what it sends.

### Repositories

Every tinkworks repository is licensed FSL-1.1-ALv2, `Copyright 2026 Jason Pearson`. mek moved in #90;
each other repository has an issue to follow it.

All directions proceed at once; agents organize the work.

## Open, asked as they come up

- The waaagh cloud service: where it runs and what it stores.
- Which off-the-shelf moderation models to start with.
- Paid tier pricing.

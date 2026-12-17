# mek-fake

A digital twin of the forge: a seeded, procedural simulation of everything mek shows, from one
developer to an open source ecosystem to an enterprise, at medium to absurd volume. The same seed and
configuration give the same universe and the same event stream.

- `Universe`: tenants, people (roles, teams, time zones), agents and their grants, repositories
  (policies, limits, pipelines, flaky tests, dependencies between them), and each repository's
  history, branches, files and code. Derived from the seed when asked for; nothing is stored, so a
  universe of millions of repositories costs what one does.
- `Simulation`: the universe in motion, an endless iterator of `Event`s in simulated time (a fake
  `Clock` it advances). Agents open, fix and land changes; CI goes red and agents fix forward; flaky
  tests recur; reviews block, get disputed and get approved; stacks land bottom-up through the merge
  queue; main goes red and recovers; claims lapse; limits are hit and raises requested; alerts
  arrive, some reachable; stale changes pile up; release days, CVE waves, flaky bursts and incidents
  come and go; people work their hours in their time zones while agents work around the clock.
- Every event carries its ground truth (`Truth`): the cause it folds into (one bad merge, one
  advisory, one stack), the person whose attention it competes for, and whether that person had to
  decide something, by when. `attention` scores a fold of the stream against it: precision and recall
  of "needed you", and items shown per decision.
- `status`: every event as one record of the Program Status Protocol (OSC 7501, revision 0.4), and
  a `Board` that keeps the latest record per path.
- `Monitor`: mek's rules, checked from the outside against any stream.
- `Forge` and `Twin`: the seam to mek-cli and the app.

## Use

```rust
use mek_fake::{Config, Level, Profile, Universe};

let config = Config::mix(&[(Profile::Enterprise, 1), (Profile::OssEcosystem, 1), (Profile::Solo, 20)])
    .level(Level::High)
    .seed(7);
let universe = Universe::new(config)?;
for event in universe.simulate().take(1_000_000) {
    // event.kind, event.truth, event.status()
}
```

Or from a file (`Config::from_toml`):

```toml
seed = 7
limit_percent = 100       # every limit, in percent of its preset

[[tenants]]
profile = "enterprise"    # solo, small-team, oss-org, oss-ecosystem, enterprise

[[tenants]]
profile = "solo"
count = 20

[volume]
level = "high"            # medium, high, ridiculous; any field below overrides it
events_per_second = 20.0  # what starts on its own, per simulated second
active_repos = 5000       # repositories with live state: this bounds memory

[rates]
main_break = 0.1
```

Profiles: `solo` (one developer on the free tier), `small-team` (3 to 10 people), `oss-org`
(maintainers, outside contributors from forks, strangers' requests, private reports), `oss-ecosystem`
(40 organizations per entry, times the scale, whose repositories depend on each other, with CVE
waves), `enterprise` (thousands of people, monorepos, policies asking for two people, agent fleets).

To run as fast as possible, iterate. To run in real time or a multiple of it, wrap the simulation in
`Paced` (or `Twin`, which shares it between threads) with a clock; neither sleeps.

## Tests

`cargo nextest run -p mek-fake`: determinism, every profile, the rules as properties (tear-pbt), the
status protocol's rules, folding against the ground truth, and a million events in bounded memory.
By hand: `cargo test -p mek-fake --release --lib -- --ignored throughput --nocapture` (events per
second) and `-- --ignored soak` (200 seeds of every profile through the monitor).

An internal crate of [mek](https://github.com/tinkworks/mek): its API follows what the
rest of the workspace needs and may change
in any release. It is not meant as a standalone library.

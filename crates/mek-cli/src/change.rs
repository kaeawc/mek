//! Changing a run: starting it again and cancelling it. A person may do it as often as the host allows,
//! an agent only within [`Writes`].

use crate::answer::ChangeView;
use crate::error::Error;
use crate::host::Repository;
use crate::model::{Run, State, Verdict};
use crate::table::Context;
use crate::time;
use mek_core::clock::lock;
use std::sync::Mutex;
use std::time::Duration;

/// How often an agent may change what `same` calls the same thing.
struct Limit {
    of: &'static str,
    times: usize,
    /// In seconds.
    within: u64,
    same: fn(&Change, &Change) -> bool,
}

const HOUR: u64 = 3_600;

/// Reruns and cancels count together, so that an agent can't go round in a circle of both.
const LIMITS: &[Limit] = &[
    // A run's number is the host's, whatever name the repository is asked for by.
    Limit { of: "one run", times: 3, within: 24 * HOUR, same: |a, b| a.run == b.run },
    Limit { of: "the runs of one repository", times: 10, within: HOUR, same: |a, b| a.repo == b.repo },
    Limit { of: "all runs together", times: 20, within: HOUR, same: |_, _| true },
];

/// The most attempts a run may have had for an agent to start another. The host counts them, so this
/// holds also for an agent that starts mek again and again.
const ATTEMPTS: u64 = 5;

struct Change {
    at: u64,
    /// In lower case: GitHub takes a name in any.
    repo: String,
    run: u64,
}

/// The changes agents asked one MCP server for, as long as it lives. No parameter of a tool reaches it.
#[derive(Default)]
pub struct Writes(Mutex<Vec<Change>>);

impl Writes {
    /// The limits in words.
    pub(crate) fn rules() -> String {
        let rules: Vec<String> =
            LIMITS.iter().map(|limit| format!("{} at most {} times in {}", limit.of, limit.times, time::span(limit.within))).collect();
        format!("An agent may rerun or cancel {}. It can't rerun a run that has had {ATTEMPTS} attempts.", rules.join(", "))
    }

    /// Whether one more is allowed at the time `now`, and counts it if `count`.
    fn one_more(&self, now: u64, repo: &Repository, run: u64, count: bool) -> Result<(), Error> {
        let new = Change { at: now, repo: repo.to_string().to_ascii_lowercase(), run };
        let mut changes = lock(&self.0);
        // The limit that ends last is the one to wait for.
        let full = LIMITS.iter().filter_map(|limit| Some((limit.full_until(&changes, &new)?, limit))).max_by_key(|(until, _)| *until);
        if let Some((at, limit)) = full {
            return Err(Error::TooOften { of: limit.of, times: limit.times, within: limit.within, at, now });
        }
        if count {
            let longest = LIMITS.iter().map(|limit| limit.within).max().unwrap_or_default();
            changes.retain(|change| change.at.saturating_add(longest) > now);
            changes.push(new);
        }
        Ok(())
    }
}

impl Limit {
    /// When this limit allows `new`, if it doesn't now.
    fn full_until(&self, changes: &[Change], new: &Change) -> Option<u64> {
        let ends = |change: &Change| change.at.saturating_add(self.within);
        let mut ends: Vec<u64> = changes.iter().filter(|change| (self.same)(change, new)).map(ends).filter(|end| *end > new.at).collect();
        ends.sort_unstable();
        ends.len().checked_sub(self.times).map(|over| ends[over])
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wish {
    Rerun { only_failed: bool },
    Cancel,
}

/// How often and how long apart mek looks whether the host shows the change.
const LOOKS: usize = 5;
const PAUSE: Duration = Duration::from_secs(2);

impl Wish {
    /// Whether the run is one that this can be done to. What mek can't tell, the host decides.
    fn fits(self, run: &Run) -> Result<(), Error> {
        let only = match (self, run.state) {
            (Wish::Rerun { .. }, State::Queued | State::Running) => "a finished run can start again",
            (Wish::Rerun { only_failed: true }, state) if state == State::Skipped || state.verdict() == Verdict::Green => {
                "a run with a failed job can repeat those"
            }
            (Wish::Cancel, state) if !matches!(state.verdict(), Verdict::Pending) && state != State::Unknown => {
                "a run that isn't finished can be cancelled"
            }
            _ => return Ok(()),
        };
        Err(Error::WrongState { only, state: run.state.word() })
    }

    /// Whether `now` shows what was done to the run `before`.
    fn shows(self, before: &Run, now: &Run) -> bool {
        match self {
            Wish::Rerun { .. } => now.attempt > before.attempt,
            Wish::Cancel => now.state.verdict() != Verdict::Pending,
        }
    }
}

/// Does it, once, and gives the run as the host shows it some seconds later. The old state can stay for
/// a moment, and who then waits for the run would get the last attempt's result.
pub(crate) async fn change(ctx: &Context, repo: &Repository, id: u64, wish: Wish) -> Result<ChangeView, Error> {
    let allowed = |count| match &ctx.writes {
        Some(writes) => writes.one_more(ctx.clock.unix().as_secs(), repo, id, count),
        None => Ok(()),
    };
    // Before any request: who asks too often costs nothing.
    allowed(false)?;
    let before = ctx.backend.run(repo, id).await?;
    wish.fits(&before)?;
    if ctx.writes.is_some() && wish != Wish::Cancel && before.attempt >= ATTEMPTS {
        return Err(Error::TooManyAttempts { attempts: before.attempt });
    }
    // From here it counts, whatever the host answers: it may have done it all the same.
    allowed(true)?;
    match wish {
        Wish::Rerun { only_failed } => ctx.backend.rerun(repo, id, only_failed).await?,
        Wish::Cancel => ctx.backend.cancel(repo, id).await?,
    }
    let mut run = before.clone();
    for look in 0..LOOKS {
        if look > 0 {
            ctx.sleeper.sleep_for(PAUSE).await;
        }
        // It is done. That a look failed isn't worth an error, which would read as if it weren't.
        if let Ok(now) = ctx.backend.run(repo, id).await {
            run = now;
        }
        if wish.shows(&before, &run) {
            break;
        }
    }
    let note = (!wish.shows(&before, &run)).then(|| match wish {
        Wish::Rerun { .. } => {
            format!("{} took the request but doesn't show the new attempt yet: look again before you wait for it", ctx.backend.host())
        }
        Wish::Cancel => format!("{} took the request; the run ends when its jobs have stopped", ctx.backend.host()),
    });
    let asked = if wish == Wish::Cancel { "cancel" } else { "rerun" };
    Ok(ChangeView { asked, run: run.id, attempt: run.attempt, state: run.state, url: run.url, note })
}

#[cfg(test)]
mod tests;

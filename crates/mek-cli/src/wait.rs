//! Waiting for a run to finish without spending the request limit, which everything that uses the same
//! GitHub account shares.

use crate::backend::BoxFut;
use crate::error::Error;
use crate::model::{Quota, Run, Verdict};
use crate::table::Context;
use mek_core::retry::Sleeper;
use std::time::Duration;

/// [`Sleeper`] as a trait object.
pub trait Sleep: Send + Sync {
    fn sleep_for(&self, time: Duration) -> BoxFut<'_, ()>;
}

impl<S: Sleeper + 'static> Sleep for S {
    fn sleep_for(&self, time: Duration) -> BoxFut<'_, ()> {
        Box::pin(self.sleep(time))
    }
}

/// How many looks in a row may fail before waiting gives up.
const FAILURES: u32 = 5;

/// Looks at the run until it has finished or `timeout` has passed, and gives it as it was last.
pub(crate) async fn finished(ctx: &Context, repo: &crate::host::Repository, id: u64, timeout: Duration) -> Result<Run, Error> {
    let started = ctx.clock.now();
    let mut failures = 0;
    let mut told = None;
    let mut last = None;
    loop {
        let look = match ctx.admit() {
            Ok(()) => ctx.backend.run(repo, id).await,
            Err(e) => Err(e),
        };
        let waited = ctx.clock.now().saturating_duration_since(started);
        let left = timeout.saturating_sub(waited);
        let now = ctx.clock.unix().as_secs();
        let pause = match look {
            Ok(run) if run.state.verdict() != Verdict::Pending || left.is_zero() => return Ok(run),
            Ok(run) => {
                failures = 0;
                if told != Some(run.state) {
                    (ctx.progress)(&format!("run {id} is {}", run.state.word()));
                    told = Some(run.state);
                }
                last = Some(run);
                interval(waited, ctx.backend.quota(), now)
            }
            Err(e) if e.ask_again().is_some_and(|at| Duration::from_secs(at.saturating_sub(now)) < left) => {
                // Not at once, also if the two clocks differ.
                let pause = Duration::from_secs(e.ask_again().unwrap_or(now).saturating_sub(now).saturating_add(1).max(10));
                (ctx.progress)(&format!("no more requests allowed; looking again in {}", crate::time::span(pause.as_secs())));
                pause
            }
            // GitHub asks for at least a minute then, and longer each time.
            Err(Error::RateLimited { resets: None, .. }) if failures < FAILURES && !left.is_zero() => {
                let pause = Duration::from_mins(1 << failures);
                failures += 1;
                (ctx.progress)(&format!("too many requests; looking again in {}", crate::time::span(pause.as_secs())));
                pause
            }
            Err(e) if e.is_transient() && failures < FAILURES && !left.is_zero() => {
                failures += 1;
                interval(waited, ctx.backend.quota(), now)
            }
            // mek's own limit came between: the run goes on, as far as it knows.
            Err(e @ (Error::TooFast { .. } | Error::Reserved { .. })) => return last.ok_or(e),
            Err(e) => return Err(e),
        };
        ctx.sleeper.sleep_for(pause.min(left)).await;
    }
}

/// How long to wait before the next look.
///
/// Ten seconds at first, later a tenth of the time waited so far, up to a minute. And never so often
/// that this one wait would spend more than a tenth of the requests that are left until the limit
/// starts again. (A look at a run that hasn't changed is free on GitHub, but that isn't counted on.)
fn interval(waited: Duration, quota: Option<Quota>, now: u64) -> Duration {
    let by_age = (waited.as_secs() / 10).clamp(10, 60);
    let by_quota = quota.map_or(0, |quota| {
        let left = quota.resets.saturating_sub(now);
        match quota.remaining / 10 {
            0 => left.saturating_add(1),
            share => left.div_ceil(share),
        }
    });
    // A limit that says it ends in a day is a clock that is wrong.
    Duration::from_secs(by_age.max(by_quota.min(3_600)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_comes_less_often_the_longer_it_takes_and_the_less_is_left() {
        let quota = |remaining, resets| Some(Quota { remaining, limit: None, resets });
        for (waited, quota, seconds) in [
            (0, None, 10),
            (200, None, 20),
            (9_999, None, 60),
            (0, quota(5_000, 3_600), 10),
            (0, quota(100, 3_000), 300),
            (0, quota(9, 1_200), 1_201),
            (0, quota(0, 1_200), 1_201),
            (0, quota(0, 0), 10),
            (0, quota(0, u64::MAX), 3_600),
        ] {
            assert_eq!(interval(Duration::from_secs(waited), quota, 0), Duration::from_secs(seconds), "{waited} {quota:?}");
        }
    }

    mod props {
        use super::*;
        use tear_pbt::prelude::*;
        use tear_pbt::property;

        /// Polling at this interval until the limit starts again spends at most a tenth of what is left,
        /// and one look.
        #[test]
        fn a_wait_never_spends_more_than_its_share() {
            property(
                (gens::u64_range(0..=15_000), gens::u64_range(0..=3_600), gens::u64_range(0..=90_000)),
                |_cx, (remaining, left, waited)| {
                    let pause = interval(Duration::from_secs(waited), Some(Quota { remaining, limit: None, resets: 1_000 + left }), 1_000)
                        .as_secs();
                    prop_assert!(pause >= 10 && left / pause <= remaining / 10 + 1);
                },
            )
            .check();
        }
    }
}

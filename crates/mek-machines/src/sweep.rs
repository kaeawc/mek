//! The sweep: stops each machine mek started that no open intention owns (docs/design.md, "The $25
//! limit" and "No machine lost or doubled").
//!
//! mek writes an intention, with its id, before it asks for a machine, and labels the machine with
//! that id. So the sweep lists the machines first and reads the open intentions after: a machine in
//! the listing had its intention written before the listing, and if that intention is still open the
//! read sees it. Read the other way round, a machine started in between would look like an orphan.
//!
//! A machine without mek's label is never touched: a tenant's app can hold its own runners beside
//! mek's machines (#165). One list call, then one stop per orphan still running.

use std::collections::BTreeSet;
use std::future::Future;

use crate::provider::{List, MachineId, ProviderError, State};

/// What a sweep did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Swept {
    /// Orphans it asked to stop, with the intention each was started for.
    pub stopped: Vec<(MachineId, String)>,
    /// Machines an open intention owns.
    pub owned: usize,
    /// Machines mek didn't start, left alone.
    pub foreign: usize,
    /// Orphans whose stop failed; the next sweep tries again.
    pub failed: Vec<(MachineId, ProviderError)>,
}

/// Why a sweep stopped nothing.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum SweepError<E> {
    /// The provider's listing failed.
    #[error("listing machines failed: {0}")]
    List(ProviderError),
    /// Reading the open intentions failed.
    #[error("reading the open intentions failed: {0}")]
    Open(E),
}

/// Lists `provider`'s machines, then calls `open` for the ids of the intentions that are open, and
/// stops each of mek's machines that isn't stopped and whose intention isn't among them.
pub async fn sweep<P, F, Fut, E>(provider: &P, open: F) -> Result<Swept, SweepError<E>>
where
    P: List,
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<BTreeSet<String>, E>>,
{
    let listed = provider.list().await.map_err(SweepError::List)?;
    let open = open().await.map_err(SweepError::Open)?;
    let mut swept = Swept::default();
    for m in listed {
        let Some(job) = m.job.filter(|j| !j.is_empty()) else {
            swept.foreign = swept.foreign.saturating_add(1);
            continue;
        };
        if open.contains(&job) {
            swept.owned = swept.owned.saturating_add(1);
        } else if m.state != State::Stopped {
            match provider.stop(&m.id).await {
                Ok(()) | Err(ProviderError::Unknown(_)) => swept.stopped.push((m.id, job)),
                Err(e) => swept.failed.push((m.id, e)),
            }
        }
    }
    Ok(swept)
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::sync::Arc;
    use std::time::Duration;

    use mek_core::clock::Fake;

    use super::*;
    use crate::fake::{FakeProvider, ready};
    use crate::money::Size;
    use crate::provider::{Job, Provider};

    fn job(id: &str) -> Job {
        Job { id: id.to_owned(), size: Size::PERFORMANCE_2X, time_limit: Duration::from_mins(10), env: Vec::new(), pool: None }
    }

    fn open(ids: &[&str]) -> impl FnOnce() -> std::future::Ready<Result<BTreeSet<String>, Infallible>> {
        let set: BTreeSet<String> = ids.iter().map(|s| (*s).to_owned()).collect();
        move || std::future::ready(Ok(set))
    }

    #[test]
    fn an_orphan_is_stopped_an_owned_machine_kept_and_a_foreign_one_never_touched() {
        let p = FakeProvider::new(Arc::new(Fake::at_unix(1_766_000_000)));
        let owned = ready(p.start(&job("i1"))).expect("start");
        let orphan = ready(p.start(&job("i2"))).expect("start");
        let runner = p.foreign("simee-runner-1");
        let swept = ready(sweep(&p, open(&["i1"]))).expect("sweep");
        assert_eq!(swept, Swept { stopped: vec![(orphan, "i2".to_owned())], owned: 1, foreign: 1, failed: vec![] });
        assert_eq!(p.running(), vec![owned, runner]);
    }

    #[test]
    fn a_stopped_orphan_is_left_and_a_failed_stop_is_tried_by_the_next_sweep() {
        let p = FakeProvider::new(Arc::new(Fake::at_unix(1_766_000_000)));
        let a = ready(p.start(&job("i1"))).expect("start");
        ready(p.stop(&a)).expect("stop");
        let b = ready(p.start(&job("i2"))).expect("start");
        p.fail_stops(1);
        let swept = ready(sweep(&p, open(&[]))).expect("sweep");
        assert_eq!(swept.stopped, vec![]);
        assert_eq!(swept.failed.len(), 1);
        let swept = ready(sweep(&p, open(&[]))).expect("sweep");
        assert_eq!(swept.stopped, vec![(b, "i2".to_owned())]);
        assert_eq!(p.running(), Vec::<MachineId>::new());
    }

    #[test]
    fn a_start_whose_answer_was_lost_is_found_once_its_intention_is_closed() {
        let p = FakeProvider::new(Arc::new(Fake::at_unix(1_766_000_000)));
        p.lose_starts(1);
        assert!(ready(p.start(&job("i1"))).is_err());
        // The intention is open while mek retries with a new one: nothing is stopped.
        let swept = ready(sweep(&p, open(&["i1", "i2"]))).expect("sweep");
        assert_eq!((swept.owned, swept.stopped.len()), (1, 0));
        // Closed: the machine nobody knew of is stopped.
        let swept = ready(sweep(&p, open(&["i2"]))).expect("sweep");
        assert_eq!(swept.stopped.len(), 1);
        assert_eq!(p.running(), Vec::<MachineId>::new());
    }

    #[test]
    fn the_open_intentions_are_read_after_the_listing() {
        // An intention written and its machine started after the listing is not in it, so the sweep
        // can't stop it, whatever the later read says.
        let p = FakeProvider::new(Arc::new(Fake::at_unix(1_766_000_000)));
        let swept = ready(sweep(&p, || {
            let started = ready(p.start(&job("late")));
            std::future::ready(started.map(|_| BTreeSet::new()).map_err(|e| e.to_string()))
        }))
        .expect("sweep");
        assert_eq!(swept, Swept::default());
        assert_eq!(p.running().len(), 1);
    }

    #[test]
    fn a_failed_listing_or_read_stops_nothing() {
        let p = FakeProvider::new(Arc::new(Fake::at_unix(1_766_000_000)));
        ready(p.start(&job("i1"))).expect("start");
        let failed = ready(sweep(&p, || std::future::ready(Err::<BTreeSet<String>, _>("down"))));
        assert_eq!(failed, Err(SweepError::Open("down")));
        assert_eq!(p.running().len(), 1);
    }
}

//! [`FakeProvider`]: machines in memory whose cost runs on a [`mek_core::clock::Clock`].
#![deny(clippy::arithmetic_side_effects)]

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Mutex;
use std::time::Duration;

use mek_core::clock::{SharedClock, lock};

use crate::money::{Cents, Size};
use crate::provider::{Job, List, Listed, MachineId, Provider, ProviderError, State, Status};

#[derive(Debug)]
struct Machine {
    job: String,
    size: Size,
    started: Duration,
    stopping: bool,
    stopped: Option<Duration>,
}

#[derive(Debug, Default)]
struct Inner {
    machines: BTreeMap<MachineId, Machine>,
    next: u64,
    fail_starts: u32,
    lose_starts: u32,
    fail_stops: u32,
    slow_stops: u32,
}

/// A provider for tests: a machine runs from `start` to `stop`, and costs its size's price for that
/// time on the clock. Starts can be refused or lost, stops can fail or take a while, and a machine
/// can vanish.
pub struct FakeProvider {
    clock: SharedClock,
    inner: Mutex<Inner>,
}

impl std::fmt::Debug for FakeProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeProvider").field("inner", &self.inner).finish_non_exhaustive()
    }
}

impl FakeProvider {
    /// No machines, on `clock`.
    pub fn new(clock: SharedClock) -> Self {
        FakeProvider { clock, inner: Mutex::default() }
    }

    /// The next `n` starts are refused: no machine is made.
    pub fn fail_starts(&self, n: u32) {
        lock(&self.inner).fail_starts = n;
    }

    /// The next `n` starts make a machine and then fail, as a call that timed out after the
    /// provider acted.
    pub fn lose_starts(&self, n: u32) {
        lock(&self.inner).lose_starts = n;
    }

    /// The next `n` stops fail.
    pub fn fail_stops(&self, n: u32) {
        lock(&self.inner).fail_stops = n;
    }

    /// The next `n` stops are accepted but leave the machine [`State::Stopping`], still costing,
    /// until a later stop.
    pub fn slow_stops(&self, n: u32) {
        lock(&self.inner).slow_stops = n;
    }

    /// Machine `id` is gone from the provider, as one removed by hand.
    pub fn forget(&self, id: &MachineId) {
        lock(&self.inner).machines.remove(id);
    }

    /// The machines that are running.
    pub fn running(&self) -> Vec<MachineId> {
        lock(&self.inner).machines.iter().filter(|(_, m)| m.stopped.is_none()).map(|(id, _)| id.clone()).collect()
    }

    fn status_now(&self, id: &MachineId) -> Result<Status, ProviderError> {
        let inner = lock(&self.inner);
        let m = inner.machines.get(id).ok_or_else(|| ProviderError::Unknown(id.clone()))?;
        let end = m.stopped.unwrap_or_else(|| self.clock.unix());
        let cost = m.size.cost(end.saturating_sub(m.started)).unwrap_or(Cents(u64::MAX));
        let state = match (m.stopped, m.stopping) {
            (Some(_), _) => State::Stopped,
            (None, true) => State::Stopping,
            (None, false) => State::Running,
        };
        Ok(Status { state, cost })
    }
}

impl Provider for FakeProvider {
    fn start(&self, job: &Job) -> impl Future<Output = Result<MachineId, ProviderError>> + Send {
        // As Fly's provider does for each call, so a dispatch's timing names it.
        crate::provider::note_step("create", 0);
        std::future::ready(self.start_now(job))
    }

    fn stop(&self, id: &MachineId) -> impl Future<Output = Result<(), ProviderError>> + Send {
        std::future::ready(self.stop_now(id))
    }

    fn status(&self, id: &MachineId) -> impl Future<Output = Result<Status, ProviderError>> + Send {
        std::future::ready(self.status_now(id))
    }
}

impl List for FakeProvider {
    fn list(&self) -> impl Future<Output = Result<Vec<Listed>, ProviderError>> + Send {
        let inner = lock(&self.inner);
        let listed = inner.machines.iter().map(|(id, m)| {
            let state = match (m.stopped, m.stopping) {
                (Some(_), _) => State::Stopped,
                (None, true) => State::Stopping,
                (None, false) => State::Running,
            };
            Listed { id: id.clone(), job: Some(m.job.clone()), state }
        });
        std::future::ready(Ok(listed.collect()))
    }
}

impl FakeProvider {
    /// A machine that mek didn't start, such as another runner in the same app: it has no job.
    pub fn foreign(&self, name: &str) -> MachineId {
        let id = MachineId(name.to_owned());
        let machine =
            Machine { job: String::new(), size: Size::PERFORMANCE_2X, started: self.clock.unix(), stopping: false, stopped: None };
        lock(&self.inner).machines.insert(id.clone(), machine);
        id
    }

    fn start_now(&self, job: &Job) -> Result<MachineId, ProviderError> {
        let mut inner = lock(&self.inner);
        if let Some(left) = inner.fail_starts.checked_sub(1) {
            inner.fail_starts = left;
            return Err(ProviderError::Refused("no capacity".into()));
        }
        let id = MachineId(format!("fake-{}", inner.next));
        inner.next = inner.next.checked_add(1).ok_or_else(|| ProviderError::Refused("out of ids".into()))?;
        let machine = Machine { job: job.id.clone(), size: job.size, started: self.clock.unix(), stopping: false, stopped: None };
        inner.machines.insert(id.clone(), machine);
        if let Some(left) = inner.lose_starts.checked_sub(1) {
            inner.lose_starts = left;
            return Err(ProviderError::Failed("timed out".into()));
        }
        Ok(id)
    }

    fn stop_now(&self, id: &MachineId) -> Result<(), ProviderError> {
        let mut inner = lock(&self.inner);
        if let Some(left) = inner.fail_stops.checked_sub(1) {
            inner.fail_stops = left;
            return Err(ProviderError::Failed("timed out".into()));
        }
        let now = self.clock.unix();
        let slow = inner.slow_stops.checked_sub(1);
        let m = inner.machines.get_mut(id).ok_or_else(|| ProviderError::Unknown(id.clone()))?;
        if m.stopped.is_none()
            && let Some(left) = slow
        {
            m.stopping = true;
            inner.slow_stops = left;
            return Ok(());
        }
        m.stopped.get_or_insert(now);
        Ok(())
    }
}

/// Runs a future that never waits, such as one of [`FakeProvider`]'s, to its end.
#[cfg(test)]
pub(crate) fn ready<F: std::future::Future>(f: F) -> F::Output {
    use std::task::{Context, Poll, Waker};
    let mut f = std::pin::pin!(f);
    match f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("the future waited"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use mek_core::clock::Fake;

    use super::*;

    fn job() -> Job {
        Job { id: "j1".into(), size: Size::PERFORMANCE_2X, time_limit: Duration::from_hours(1), env: Vec::new(), pool: None }
    }

    #[test]
    fn a_machine_costs_its_price_while_it_runs() {
        let clock = Fake::default();
        let p = FakeProvider::new(Arc::new(clock.clone()));
        let id = ready(p.start(&job())).expect("ok");
        assert_eq!(p.running(), vec![id.clone()]);
        clock.advance(Duration::from_mins(30));
        assert_eq!(ready(p.status(&id)), Ok(Status { state: State::Running, cost: Cents(5) }));
        clock.advance(Duration::from_mins(30));
        ready(p.stop(&id)).expect("ok");
        clock.advance(Duration::from_hours(10));
        assert_eq!(ready(p.status(&id)), Ok(Status { state: State::Stopped, cost: Cents(9) }));
        ready(p.stop(&id)).expect("ok");
        assert_eq!(p.running(), Vec::<MachineId>::new());
    }

    #[test]
    fn failures_are_injected_and_unknown_ids_refused() {
        let p = FakeProvider::new(Arc::new(Fake::default()));
        p.fail_starts(1);
        assert!(matches!(ready(p.start(&job())), Err(ProviderError::Refused(_))));
        assert_eq!(p.running(), Vec::<MachineId>::new());
        p.lose_starts(1);
        assert!(matches!(ready(p.start(&job())), Err(ProviderError::Failed(_))));
        assert_eq!(p.running().len(), 1);
        let id = ready(p.start(&job())).expect("ok");
        p.slow_stops(1);
        ready(p.stop(&id)).expect("ok");
        assert_eq!(ready(p.status(&id)).map(|s| s.state), Ok(State::Stopping));
        ready(p.stop(&id)).expect("ok");
        assert_eq!(ready(p.status(&id)).map(|s| s.state), Ok(State::Stopped));
        p.fail_stops(1);
        assert!(ready(p.stop(&id)).is_err());
        ready(p.stop(&id)).expect("ok");
        let other = MachineId("nope".into());
        assert_eq!(ready(p.status(&other)), Err(ProviderError::Unknown(other.clone())));
        assert_eq!(ready(p.stop(&other)), Err(ProviderError::Unknown(other)));
        p.forget(&id);
        assert_eq!(ready(p.status(&id)), Err(ProviderError::Unknown(id.clone())));
    }
}

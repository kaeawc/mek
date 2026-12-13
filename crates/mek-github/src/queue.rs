//! The pull requests waiting to be looked at, in memory: a restart loses them (docs/hosting.md).

use crate::settings::Repository;
use mek_core::clock::lock;
use std::collections::VecDeque;
use std::sync::Mutex;
use tokio::sync::Notify;

/// More than this many waiting pull requests are refused, and GitHub shows those deliveries as failed.
pub(crate) const MAX_WAITING: usize = 100;

/// A pull request to look at. Nothing here says what it looked like when GitHub sent the event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Job {
    pub(crate) repository: Repository,
    pub(crate) number: u64,
    pub(crate) installation: u64,
}

#[derive(Default)]
struct Waiting {
    jobs: VecDeque<Job>,
    closed: bool,
}

#[derive(Default)]
pub(crate) struct Queue {
    waiting: Mutex<Waiting>,
    wake: Notify,
}

impl Queue {
    /// Adds `job`; false when the queue is full or closed. One that is already waiting isn't added
    /// again, as the worker will see the newest state anyway. One that the worker has begun is, as it
    /// may have read the state before this event.
    pub(crate) fn push(&self, job: Job) -> bool {
        let mut waiting = lock(&self.waiting);
        if waiting.closed {
            return false;
        }
        if !waiting.jobs.contains(&job) {
            if waiting.jobs.len() >= MAX_WAITING {
                return false;
            }
            waiting.jobs.push_back(job);
        }
        drop(waiting);
        self.wake.notify_one();
        true
    }

    /// The next job. With `closing`, an empty queue closes, and takes no more.
    pub(crate) fn take(&self, closing: bool) -> Option<Job> {
        let mut waiting = lock(&self.waiting);
        let job = waiting.jobs.pop_front();
        waiting.closed |= closing && job.is_none();
        job
    }

    /// Resolves when a job was added since the last call.
    pub(crate) async fn added(&self) {
        self.wake.notified().await;
    }

    pub(crate) fn len(&self) -> usize {
        lock(&self.waiting).jobs.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Model (tear-pbt): whatever the order of events and work, each accepted event is followed by a
    /// look at its pull request, no pull request waits twice, and the queue stays within its limit.
    mod model {
        use super::*;
        use std::collections::BTreeSet;
        use tear_pbt::prelude::*;
        use tear_pbt::property;

        #[test]
        fn every_accepted_event_is_looked_at() {
            let repository = crate::fake::repository();
            let max = u64::try_from(MAX_WAITING).expect("small");
            // 0 takes a job; any other number is an event for that pull request.
            let step = gens::one_of(vec![gens::u64_range(0..=0), gens::u64_range(1..=3), gens::u64_range(1..=max.saturating_mul(2))]);
            property(gens::vec(step, 0..=400), |_cx, steps: Vec<u64>| {
                let queue = Queue::default();
                let mut unseen = BTreeSet::new();
                for number in steps {
                    if number == 0 {
                        let taken = queue.take(false).map(|job| job.number);
                        prop_assert_eq!(taken.is_none(), unseen.is_empty());
                        prop_assert!(taken.is_none_or(|n| unseen.remove(&n)), "{taken:?} was waiting twice");
                    } else if queue.push(Job { repository: repository.clone(), number, installation: 1 }) {
                        unseen.insert(number);
                    } else {
                        prop_assert_eq!(unseen.len(), MAX_WAITING);
                    }
                    prop_assert_eq!(queue.len(), unseen.len());
                }
                while let Some(job) = queue.take(true) {
                    prop_assert!(unseen.remove(&job.number));
                }
                prop_assert!(unseen.is_empty());
                prop_assert!(!queue.push(Job { repository: repository.clone(), number: 1, installation: 1 }), "it is closed");
            })
            .check();
        }
    }
}

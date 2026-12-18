//! The parts of a push-to-verdict time, measured on mek's clock.
//!
//! A pull request's job passes four marks: the delivery accepted (`receipt`, which is also when it
//! was queued), the worker taking it up, the run opened with its files read (the plan), the
//! program's jobs answered, and the verdict posted. The gaps between them are the parts named in
//! `mek_telemetry::metrics::Part`.

use crate::time;
use mek_core::clock::Clock;
use mek_telemetry::metrics::{Metrics, Part};
use std::sync::Mutex;

/// The marks of one attempt at one pull request's job. Marks are milliseconds on the Unix clock.
pub(crate) struct Stages {
    /// The delivery accepted and queued; `None` for a job that has no delivery time.
    receipt: Option<i64>,
    picked: i64,
    marks: Mutex<Marks>,
}

#[derive(Default)]
struct Marks {
    planned: Option<i64>,
    answered: Option<i64>,
}

impl Stages {
    /// Starts when the worker takes the job up.
    pub(crate) fn picked(receipt: Option<i64>, clock: &dyn Clock) -> Self {
        Stages { receipt, picked: time::unix_ms(clock), marks: Mutex::default() }
    }

    fn marks(&self) -> std::sync::MutexGuard<'_, Marks> {
        self.marks.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The run is open and its files are read: the program is about to start.
    pub(crate) fn planned(&self, clock: &dyn Clock) {
        self.marks().planned = Some(time::unix_ms(clock));
    }

    /// The program has ended and its jobs are answered.
    pub(crate) fn answered(&self, clock: &dyn Clock) {
        self.marks().answered = Some(time::unix_ms(clock));
    }

    /// Observes each part whose two marks are known, with the verdict posted `now`.
    pub(crate) fn observe(&self, metrics: &Metrics, clock: &dyn Clock) {
        let posted = time::unix_ms(clock);
        let marks = self.marks();
        if let Some(receipt) = self.receipt {
            metrics.observe_part(Part::Queue, self.picked.saturating_sub(receipt));
        }
        if let Some(planned) = marks.planned {
            metrics.observe_part(Part::Plan, planned.saturating_sub(self.picked));
            if let Some(answered) = marks.answered {
                metrics.observe_part(Part::Jobs, answered.saturating_sub(planned));
                metrics.observe_part(Part::Checks, posted.saturating_sub(answered));
            }
        }
    }
}

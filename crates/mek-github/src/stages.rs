//! The parts of a push-to-verdict time, measured on mek's clock.
//!
//! A pull request's job passes four marks: the delivery accepted (`receipt`, which is also when it
//! was queued), the worker taking it up, the run opened with its files read (the plan), the
//! program's jobs answered, and the verdict posted. The gaps between them are the parts named in
//! `mek_telemetry::metrics::Part`, and [`Stages::trace`] makes them a run's trace, with the time no part
//! covers as `unattributed` (#190).

use crate::time;
use mek_core::clock::Clock;
use mek_runs::trace::Trace;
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

    /// The attempt's trace with the verdict posted at `posted`: a root from the receipt (or the take-up,
    /// without one) to the verdict, and a span for each part whose two marks are known (#190).
    pub(crate) fn trace(&self, posted: i64) -> Trace {
        let marks = self.marks();
        let mut trace = Trace::new("push to verdict", self.receipt.unwrap_or(self.picked));
        let root = trace.root();
        if let Some(receipt) = self.receipt {
            trace.record(root, Part::Queue.as_str(), receipt, self.picked);
        }
        if let Some(planned) = marks.planned {
            trace.record(root, Part::Plan.as_str(), self.picked, planned);
            if let Some(answered) = marks.answered {
                trace.record(root, Part::Jobs.as_str(), planned, answered);
                trace.record(root, Part::Checks.as_str(), answered, posted);
            }
        }
        trace.close(root, posted);
        trace
    }

    /// Observes each part whose two marks are known, and the time no part covers, with the verdict posted
    /// `now`. Returns the trace it observed.
    pub(crate) fn observe(&self, metrics: &Metrics, clock: &dyn Clock) -> Trace {
        let trace = self.trace(time::unix_ms(clock));
        for (id, span) in trace.spans() {
            if let (Some(part), Some(millis)) = (Part::from_name(&span.name), span.millis()) {
                metrics.observe_part(part, millis);
            }
            if let Some(gap) = trace.unattributed(id).filter(|_| trace.children(id).next().is_some()) {
                metrics.observe_unattributed(&span.name, gap);
            }
        }
        trace
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mek_core::clock::Fake;
    use std::time::Duration;

    #[test]
    fn the_parts_cover_the_trace_with_nothing_unattributed() {
        let fake = Fake::at_unix(1_700_000_000);
        let receipt = time::unix_ms(&fake);
        fake.advance(Duration::from_millis(15));
        let stages = Stages::picked(Some(receipt), &fake);
        fake.advance(Duration::from_millis(200));
        stages.planned(&fake);
        fake.advance(Duration::from_millis(40));
        stages.answered(&fake);
        fake.advance(Duration::from_millis(90));
        let trace = stages.trace(time::unix_ms(&fake));
        assert_eq!(trace.unattributed(trace.root()), Some(0));
        assert_eq!(trace.to_string(), "push to verdict  345 ms\n  queue  15 ms\n  plan  200 ms\n  jobs  40 ms\n  checks  90 ms\n");
    }

    #[test]
    fn a_part_without_its_marks_shows_as_unattributed() {
        let fake = Fake::at_unix(1_700_000_000);
        let receipt = time::unix_ms(&fake);
        fake.advance(Duration::from_millis(10));
        let stages = Stages::picked(Some(receipt), &fake);
        // The program never started: only the queue is known, and the rest of the time is nobody's.
        fake.advance(Duration::from_millis(70));
        let trace = stages.trace(time::unix_ms(&fake));
        assert_eq!(trace.unattributed(trace.root()), Some(70));
    }
}

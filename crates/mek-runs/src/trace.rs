//! A run's trace: a tree of timed spans, and the time in each span that nothing accounts for.
//!
//! The owner's rule (#189): every millisecond of a run is attributed. A span's time is either covered by its
//! children or, when it has none, is its own named work. What its children leave uncovered is
//! [`Trace::unattributed`]: a gap nobody named, and a bug above a small budget.
//!
//! Times are milliseconds on mek's [`Clock`](mek_core::clock::Clock), read by the caller: this module reads no
//! clock, so the tests drive it with exact numbers.

use std::fmt;

/// A span in one [`Trace`]. Only meaningful in the trace that made it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SpanId(usize);

/// One timed part of a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    /// What the time was spent on: a stage (`plan`), a call (`github GET /repos/{owner}/{repo}/pulls/{n}`).
    pub name: String,
    /// `None` for the root.
    pub parent: Option<SpanId>,
    /// Milliseconds on mek's clock.
    pub start: i64,
    /// `None` while the span is open.
    pub end: Option<i64>,
}

impl Span {
    /// Its length, once closed. A span closed before it started is 0, never negative.
    pub fn millis(&self) -> Option<i64> {
        self.end.map(|end| end.saturating_sub(self.start).max(0))
    }
}

/// The spans of one run attempt, the first being the root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trace {
    spans: Vec<Span>,
}

impl Trace {
    /// A trace whose root, `name`, starts at `start`.
    pub fn new(name: &str, start: i64) -> Self {
        Trace { spans: vec![Span { name: name.to_owned(), parent: None, start, end: None }] }
    }

    /// The root span.
    pub fn root(&self) -> SpanId {
        SpanId(0)
    }

    /// Opens a child of `parent`. A child that starts before its parent is clipped to it when time is counted.
    pub fn open(&mut self, parent: SpanId, name: &str, start: i64) -> SpanId {
        self.spans.push(Span { name: name.to_owned(), parent: Some(parent), start, end: None });
        SpanId(self.spans.len() - 1)
    }

    /// Closes a span at `end`. Closing it again moves its end: the last close counts.
    pub fn close(&mut self, span: SpanId, end: i64) {
        if let Some(s) = self.spans.get_mut(span.0) {
            s.end = Some(end);
        }
    }

    /// A child that started and ended already, such as a part known from two marks.
    pub fn record(&mut self, parent: SpanId, name: &str, start: i64, end: i64) -> SpanId {
        let id = self.open(parent, name, start);
        self.close(id, end);
        id
    }

    /// Closes every span still open, the root included, at `end`.
    pub fn close_all(&mut self, end: i64) {
        for span in &mut self.spans {
            if span.end.is_none() {
                span.end = Some(end);
            }
        }
    }

    /// The span, if it belongs to this trace.
    pub fn span(&self, span: SpanId) -> Option<&Span> {
        self.spans.get(span.0)
    }

    /// Every span with its id, the root first, then in the order they were opened.
    pub fn spans(&self) -> impl Iterator<Item = (SpanId, &Span)> {
        self.spans.iter().enumerate().map(|(i, s)| (SpanId(i), s))
    }

    /// The direct children of `span`, in the order they were opened.
    pub fn children(&self, span: SpanId) -> impl Iterator<Item = (SpanId, &Span)> {
        self.spans().filter(move |(_, s)| s.parent == Some(span))
    }

    /// The time in `span` that none of its closed children covers. A span with no children is its own work: 0.
    /// `None` while `span` is open.
    pub fn unattributed(&self, span: SpanId) -> Option<i64> {
        let me = self.span(span)?;
        let end = me.end?;
        let start = me.start;
        let length = end.saturating_sub(start).max(0);
        let mut covered: Vec<(i64, i64)> = self
            .children(span)
            .filter_map(|(_, child)| Some((child.start.max(start), child.end?.min(end))))
            .filter(|(from, to)| from < to)
            .collect();
        if covered.is_empty() {
            return if self.children(span).next().is_some() { Some(length) } else { Some(0) };
        }
        covered.sort_unstable();
        let mut sum = 0i64;
        let (mut from, mut to) = covered[0];
        for &(f, t) in &covered[1..] {
            if f > to {
                sum = sum.saturating_add(to - from);
                (from, to) = (f, t);
            } else {
                to = to.max(t);
            }
        }
        sum = sum.saturating_add(to - from);
        Some(length.saturating_sub(sum).max(0))
    }

    /// The closed span with the most unattributed time, and that time; `None` if every closed span has none.
    pub fn worst_gap(&self) -> Option<(SpanId, i64)> {
        self.spans()
            .filter_map(|(id, _)| Some((id, self.unattributed(id)?)))
            .filter(|&(_, gap)| gap > 0)
            .max_by_key(|&(id, gap)| (gap, std::cmp::Reverse(id.0)))
    }

    fn depth(&self, mut span: SpanId) -> usize {
        let mut depth = 0;
        while let Some(parent) = self.span(span).and_then(|s| s.parent) {
            depth += 1;
            span = parent;
            if depth > self.spans.len() {
                break;
            }
        }
        depth
    }
}

/// The tree as text, one span a line, indented by depth: `plan  312 ms  (unattributed 4 ms)`.
impl fmt::Display for Trace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut order = Vec::with_capacity(self.spans.len());
        let mut stack = vec![self.root()];
        while let Some(span) = stack.pop() {
            order.push(span);
            let mut kids: Vec<SpanId> = self.children(span).map(|(id, _)| id).collect();
            kids.reverse();
            stack.extend(kids);
        }
        for span in order {
            let Some(s) = self.span(span) else { continue };
            let indent = "  ".repeat(self.depth(span));
            match (s.millis(), self.unattributed(span)) {
                (Some(ms), Some(gap)) if gap > 0 => writeln!(f, "{indent}{}  {ms} ms  (unattributed {gap} ms)", s.name)?,
                (Some(ms), _) => writeln!(f, "{indent}{}  {ms} ms", s.name)?,
                (None, _) => writeln!(f, "{indent}{}  open", s.name)?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contiguous_children_leave_nothing_unattributed() {
        let mut t = Trace::new("run", 0);
        let root = t.root();
        t.record(root, "queue", 0, 10);
        t.record(root, "plan", 10, 40);
        t.record(root, "jobs", 40, 90);
        t.record(root, "checks", 90, 100);
        t.close(root, 100);
        assert_eq!(t.unattributed(root), Some(0));
        assert_eq!(t.worst_gap(), None);
    }

    #[test]
    fn a_gap_between_children_is_unattributed() {
        let mut t = Trace::new("run", 0);
        let root = t.root();
        t.record(root, "plan", 0, 30);
        t.record(root, "jobs", 45, 100);
        t.close(root, 100);
        assert_eq!(t.unattributed(root), Some(15));
        assert_eq!(t.worst_gap(), Some((root, 15)));
    }

    #[test]
    fn overlapping_children_count_once() {
        let mut t = Trace::new("jobs", 0);
        let root = t.root();
        t.record(root, "lockRules", 0, 60);
        t.record(root, "repoRules", 10, 50);
        t.record(root, "plan", 55, 80);
        t.close(root, 100);
        assert_eq!(t.unattributed(root), Some(20));
    }

    #[test]
    fn children_outside_their_parent_are_clipped() {
        let mut t = Trace::new("run", 10);
        let root = t.root();
        t.record(root, "early", 0, 20);
        t.record(root, "late", 90, 200);
        t.close(root, 100);
        assert_eq!(t.unattributed(root), Some(80 - 10));
    }

    #[test]
    fn a_leaf_is_its_own_work_and_an_open_span_has_no_answer() {
        let mut t = Trace::new("run", 0);
        let root = t.root();
        let plan = t.open(root, "plan", 0);
        assert_eq!(t.unattributed(root), None, "open");
        t.close(plan, 30);
        t.close(root, 30);
        assert_eq!(t.unattributed(plan), Some(0));
        assert_eq!(t.unattributed(root), Some(0));
    }

    #[test]
    fn only_open_children_leave_the_whole_span_unattributed() {
        let mut t = Trace::new("run", 0);
        let root = t.root();
        t.open(root, "plan", 0);
        t.close(root, 50);
        assert_eq!(t.unattributed(root), Some(50));
    }

    #[test]
    fn close_all_ends_what_is_open() {
        let mut t = Trace::new("run", 0);
        let root = t.root();
        let checks = t.open(root, "checks", 5);
        t.close_all(9);
        assert_eq!(t.span(checks).and_then(Span::millis), Some(4));
        assert_eq!(t.span(root).and_then(Span::millis), Some(9));
    }

    #[test]
    fn the_tree_prints_with_its_gaps() {
        let mut t = Trace::new("run", 0);
        let root = t.root();
        let plan = t.record(root, "plan", 0, 30);
        t.record(plan, "github GET /repos/{owner}/{repo}/pulls/{n}", 2, 20);
        t.record(root, "jobs", 30, 50);
        t.close(root, 50);
        assert_eq!(
            t.to_string(),
            "run  50 ms\n  plan  30 ms  (unattributed 12 ms)\n    github GET /repos/{owner}/{repo}/pulls/{n}  18 ms\n  jobs  20 ms\n"
        );
    }

    mod props {
        use super::super::*;
        use tear_pbt::prelude::*;
        use tear_pbt::property;

        /// Unattributed time is never negative, never more than the span, and is exactly the span minus the
        /// union of its children, checked against a millisecond-by-millisecond count.
        #[test]
        fn unattributed_is_the_span_minus_the_union_of_its_children() {
            let child = gens::tuple((gens::i64_range(-20..=120), gens::i64_range(0..=60)));
            property(gens::vec(child, 0..=8), |_cx, kids: Vec<(i64, i64)>| {
                let mut t = Trace::new("run", 0);
                let root = t.root();
                for &(start, len) in &kids {
                    t.record(root, "kid", start, start + len);
                }
                t.close(root, 100);
                let gap = t.unattributed(root).expect("closed");
                let counted = if kids.is_empty() {
                    0
                } else {
                    (0..100i64).filter(|&ms| !kids.iter().any(|&(s, l)| s <= ms && ms < s + l)).fold(0i64, |n, _| n + 1)
                };
                prop_assert!((0..=100).contains(&gap), "{gap}");
                prop_assert_eq!(gap, counted);
            })
            .check();
        }
    }
}

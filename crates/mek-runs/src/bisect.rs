//! The bisect of a red group on main (#40): which merge of the group broke the job that failed.
//!
//! A run of main covers a group of merges (see [`main_runs`](crate::main_runs)). When it is red, the
//! merges after main's last green run, through the red run's head, are the suspects: the last green head
//! passed, the red head failed. [`Bisect`] says which merge to test next, the middle one of those still
//! in doubt, and narrows by half with each result, until one merge is left: the first where the job
//! fails.
//!
//! **The red head is not tested again.** The red run's own failure is the head's result, flaky when the
//! caller knows it failed and then passed on a retry ([`Bisect::new`]). So a group of one merge needs no
//! test, and when every merge before the head passed, the answer is the head on the red run's word alone:
//! [`Step::Found`]'s `red_run_only` says so. A result recorded for the head counts like any other.
//!
//! Until mek has machines (#49), a test is GitHub's `ci.yml` started at the merge with the failed job's
//! name ([`Dispatch`]). The bisect keeps no state of its own: the group and the results so far give the
//! same next step after a restart, in whatever order the results are recorded — the answer, the merge it
//! names and where results disagree included.
//!
//! **A flaky result** — the job failed, then passed on a retry — counts as a failure: a merge where the
//! job can fail at all is at or after the one that brought the failure, intermittent or not. The answer
//! says when the merge it names rests on flaky results only ([`Step::Found`]'s `flaky`), so whoever reads
//! it knows to doubt it. Results that disagree — a pass at or after a merge where the job failed, the red
//! head included — end the bisect with no merge named ([`Step::Contradicted`]), at the first merge where
//! the job failed.

use crate::Commit;

/// The workflow mek starts to test one merge, until it has machines of its own.
pub const WORKFLOW: &str = "ci.yml";

/// How the failed job went at one merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tested {
    Passed,
    Failed,
    /// It failed, then passed on a retry: counted as a failure, and the answer says so.
    Flaky,
}

/// The job that made main red: what each test reruns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RedJob {
    /// The branch whose `ci.yml` is started: the default branch.
    pub branch: String,
    /// The failed job's name, as GitHub lists it.
    pub job: String,
    /// The failed test, when it is known.
    pub test: Option<String>,
}

/// One start of [`WORKFLOW`]: on `branch`'s workflow file, at the merge `at`, for `job` (and `test`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dispatch {
    pub workflow: &'static str,
    pub branch: String,
    pub job: String,
    pub at: Commit,
    pub test: Option<String>,
}

/// What the bisect does next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Test this merge, and record how it went.
    Dispatch(Dispatch),
    /// The merge that broke the job. `flaky` when every result that names it was flaky; `red_run_only`
    /// when it is the red head and nothing but the red run's own failure names it.
    Found { merge: Commit, flaky: bool, red_run_only: bool },
    /// The results disagree: a pass at or after `at`, the first merge where the job failed.
    Contradicted { at: Commit },
}

/// A result for a commit that isn't a merge of the group.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
#[error("{0} is not a merge of the group")]
pub struct NotInGroup(pub String);

/// The bisect of one red group. See the [module](self).
///
/// Its state is the newest merge that passed and the oldest that failed, so the order of the results
/// doesn't matter: the results disagree exactly when `lo > hi`.
#[derive(Clone, Debug)]
pub struct Bisect {
    /// Oldest first; the last is the red run's head.
    merges: Vec<Commit>,
    /// The first merge still in doubt: one past the newest merge that passed.
    lo: usize,
    /// The oldest merge where the job failed; the red head until a result says otherwise.
    hi: usize,
    /// Whether every result at `hi` was flaky.
    hi_flaky: bool,
    /// Whether a result was recorded for the red head, besides the red run.
    head_retested: bool,
}

impl Bisect {
    /// The bisect of `merges`, oldest first: those after main's last green run, through the red run's
    /// head, which is the last and failed in the red run — flaky when the caller knows the job then passed
    /// on a retry. `None` for an empty group.
    pub fn new(merges: Vec<Commit>, red_run_flaky: bool) -> Option<Bisect> {
        let hi = merges.len().checked_sub(1)?;
        Some(Bisect { merges, lo: 0, hi, hi_flaky: red_run_flaky, head_retested: false })
    }

    /// The merges of the group, oldest first.
    pub fn merges(&self) -> &[Commit] {
        &self.merges
    }

    /// Records how the job went at `at`. A result that settles nothing new — at a merge already known to
    /// pass or to fail — changes nothing, so a result recorded twice or late is harmless.
    pub fn record(&mut self, at: &Commit, tested: Tested) -> Result<(), NotInGroup> {
        let Some(i) = self.merges.iter().position(|merge| merge == at) else { return Err(NotInGroup(at.as_str().to_owned())) };
        match tested {
            // `i < merges.len()`, so `i + 1` can't overflow.
            Tested::Passed => self.lo = self.lo.max(i.saturating_add(1)),
            Tested::Failed | Tested::Flaky => {
                if i.saturating_add(1) == self.merges.len() {
                    self.head_retested = true;
                }
                if i < self.hi {
                    self.hi = i;
                    self.hi_flaky = tested == Tested::Flaky;
                } else if i == self.hi && tested == Tested::Failed {
                    // A sure failure where a flaky one named the merge makes it sure.
                    self.hi_flaky = false;
                }
            }
        }
        Ok(())
    }

    /// The next step: test the middle merge of those in doubt, or the answer.
    pub fn step(&self, red: &RedJob) -> Step {
        // `hi < merges.len()` always; `lo` may be past it only when the results disagree.
        let at = |i: usize| self.merges.get(i).cloned().unwrap_or_else(|| unreachable!("{i} is within the group"));
        if self.lo > self.hi {
            return Step::Contradicted { at: at(self.hi) };
        }
        if self.lo == self.hi {
            let red_run_only = self.hi.saturating_add(1) == self.merges.len() && !self.head_retested;
            return Step::Found { merge: at(self.hi), flaky: self.hi_flaky, red_run_only };
        }
        let middle = self.lo.saturating_add(self.hi.saturating_sub(self.lo) / 2);
        Step::Dispatch(Dispatch {
            workflow: WORKFLOW,
            branch: red.branch.clone(),
            job: red.job.clone(),
            at: at(middle),
            test: red.test.clone(),
        })
    }
}

/// The most tests a group of `n` merges needs: `ceil(log2 n)`, none for one merge.
pub fn most_steps(n: usize) -> u32 {
    n.max(1).next_power_of_two().trailing_zeros()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merge(i: usize) -> Commit {
        Commit::new(&format!("{i:040x}")).expect("a commit")
    }

    fn group(n: usize) -> Vec<Commit> {
        (0..n).map(merge).collect()
    }

    fn red() -> RedJob {
        RedJob { branch: "main".to_owned(), job: "rust".to_owned(), test: None }
    }

    #[test]
    fn an_empty_group_has_no_bisect() {
        assert!(Bisect::new(Vec::new(), false).is_none());
    }

    #[test]
    fn a_single_merge_group_needs_no_step_and_says_the_red_run_alone_names_it() {
        let bisect = Bisect::new(group(1), false).expect("a group");
        assert_eq!(bisect.step(&red()), Step::Found { merge: merge(0), flaky: false, red_run_only: true });
        assert_eq!(most_steps(1), 0);
    }

    /// Regression (review of #40): a red run that failed and then passed on a retry named the head with
    /// `flaky: false`, and an answer that rests on the red run alone didn't say so.
    #[test]
    fn a_flaky_red_head_is_named_flaky_and_on_the_red_run_alone() {
        let mut bisect = Bisect::new(group(3), true).expect("a group");
        assert_eq!(bisect.step(&red()), Step::Dispatch(Dispatch { at: merge(1), ..dispatch_at(0) }));
        bisect.record(&merge(1), Tested::Passed).expect("in the group");
        assert_eq!(bisect.step(&red()), Step::Found { merge: merge(2), flaky: true, red_run_only: true });
        bisect.record(&merge(2), Tested::Failed).expect("in the group");
        assert_eq!(bisect.step(&red()), Step::Found { merge: merge(2), flaky: false, red_run_only: false }, "a retest makes it sure");
    }

    fn dispatch_at(i: usize) -> Dispatch {
        Dispatch { workflow: "ci.yml", branch: "main".to_owned(), job: "rust".to_owned(), at: merge(i), test: None }
    }

    /// Regression (review of #40): where the results disagree depended on the order they were recorded in.
    #[test]
    fn contradicted_names_the_same_merge_in_either_order() {
        for order in [[(1, Tested::Failed), (2, Tested::Passed)], [(2, Tested::Passed), (1, Tested::Failed)]] {
            let mut bisect = Bisect::new(group(4), false).expect("a group");
            for (i, tested) in order {
                bisect.record(&merge(i), tested).expect("in the group");
            }
            assert_eq!(bisect.step(&red()), Step::Contradicted { at: merge(1) }, "{order:?}");
        }
    }

    #[test]
    fn the_first_step_starts_ci_at_the_middle_merge_for_the_failed_job() {
        let red = RedJob { branch: "main".to_owned(), job: "rust".to_owned(), test: Some("a_test".to_owned()) };
        let bisect = Bisect::new(group(3), false).expect("a group");
        let expected = Dispatch {
            workflow: "ci.yml",
            branch: "main".to_owned(),
            job: "rust".to_owned(),
            at: merge(1),
            test: Some("a_test".to_owned()),
        };
        assert_eq!(bisect.step(&red), Step::Dispatch(expected));
    }

    #[test]
    fn a_result_outside_the_group_is_refused() {
        let mut bisect = Bisect::new(group(3), false).expect("a group");
        assert_eq!(bisect.record(&merge(9), Tested::Passed), Err(NotInGroup(merge(9).as_str().to_owned())));
    }

    #[test]
    fn a_pass_at_the_red_head_contradicts_the_red_run() {
        let mut bisect = Bisect::new(group(3), false).expect("a group");
        bisect.record(&merge(2), Tested::Passed).expect("in the group");
        assert_eq!(bisect.step(&red()), Step::Contradicted { at: merge(2) });
        // Nothing after a contradiction names a merge; it moves to the first failure.
        bisect.record(&merge(0), Tested::Failed).expect("in the group");
        assert_eq!(bisect.step(&red()), Step::Contradicted { at: merge(0) });
    }

    #[test]
    fn a_failure_before_a_pass_contradicts_it() {
        let mut bisect = Bisect::new(group(4), false).expect("a group");
        bisect.record(&merge(1), Tested::Passed).expect("in the group");
        bisect.record(&merge(0), Tested::Flaky).expect("in the group");
        assert_eq!(bisect.step(&red()), Step::Contradicted { at: merge(0) });
    }

    #[test]
    fn a_flaky_result_names_the_merge_and_says_so() {
        let mut bisect = Bisect::new(group(2), false).expect("a group");
        bisect.record(&merge(0), Tested::Flaky).expect("in the group");
        assert_eq!(bisect.step(&red()), Step::Found { merge: merge(0), flaky: true, red_run_only: false });
        bisect.record(&merge(0), Tested::Failed).expect("in the group");
        let sure = Step::Found { merge: merge(0), flaky: false, red_run_only: false };
        assert_eq!(bisect.step(&red()), sure, "a sure failure there makes it sure");
    }

    #[test]
    fn most_steps_is_the_ceiling_of_log2() {
        for (n, steps) in [(0, 0), (1, 0), (2, 1), (3, 2), (4, 2), (5, 3), (8, 3), (9, 4), (250, 8)] {
            assert_eq!(most_steps(n), steps, "{n}");
        }
    }

    /// Model (tear-pbt): the bisect against an oracle for the job at each merge.
    mod model {
        use super::*;
        use tear_pbt::prelude::*;
        use tear_pbt::property;

        fn index(n: u64) -> usize {
            usize::try_from(n).expect("small")
        }

        /// Runs the bisect to its end, asking `oracle`; the dispatched merges, in order, and the end.
        fn run(n: usize, oracle: impl Fn(usize) -> Tested) -> (Vec<usize>, Step) {
            let mut bisect = Bisect::new(group(n), oracle(n - 1) == Tested::Flaky).expect("a group");
            let mut asked = Vec::new();
            loop {
                match bisect.step(&red()) {
                    Step::Dispatch(dispatch) => {
                        let i = bisect.merges().iter().position(|m| *m == dispatch.at).expect("a merge of the group");
                        asked.push(i);
                        bisect.record(&dispatch.at, oracle(i)).expect("in the group");
                        assert!(asked.len() <= n, "the bisect doesn't end");
                    }
                    end => return (asked, end),
                }
            }
        }

        /// The job passes before the merge `k` that broke it and fails (or is flaky) from it on: the bisect
        /// ends on `k`, within `ceil(log2 n)` tests, asking no merge twice, and says whether its answer
        /// rests on a flaky result.
        #[test]
        fn it_always_ends_on_the_first_bad_merge() {
            let case = gens::tuple((gens::u64_range(1..=80), gens::u64_range(0..=79), gens::vec(gens::bool(), 80..=80)));
            property(case, |_cx, (n, k, flaky): (u64, u64, Vec<bool>)| {
                let n = index(n);
                let k = index(k) % n;
                let oracle = |i: usize| match (i < k, flaky[i]) {
                    (true, _) => Tested::Passed,
                    (false, true) => Tested::Flaky,
                    (false, false) => Tested::Failed,
                };
                let (asked, end) = run(n, oracle);
                // The red run is the head's result: the answer is flaky as `k`'s result is, and rests on the red
                // run alone when it names the head.
                prop_assert_eq!(end, Step::Found { merge: merge(k), flaky: flaky[k], red_run_only: k + 1 == n });
                prop_assert!(asked.len() <= usize::try_from(most_steps(n)).expect("small"), "{n} merges took {}", asked.len());
                let mut unique = asked.clone();
                unique.sort_unstable();
                unique.dedup();
                prop_assert_eq!(unique.len(), asked.len());
                prop_assert!(!asked.contains(&(n - 1)), "the red head is never tested again");
            })
            .check();
        }

        /// Whatever the job does at each merge, the bisect ends within `ceil(log2 n)` tests on a merge where
        /// it didn't pass, right after one where it did (or the last green run).
        #[test]
        fn any_results_end_within_the_bound_on_a_boundary() {
            let case = gens::tuple((gens::u64_range(1..=80), gens::vec(gens::u64_range(0..=2), 80..=80)));
            property(case, |_cx, (n, results): (u64, Vec<u64>)| {
                let n = index(n);
                let oracle = |i: usize| [Tested::Passed, Tested::Failed, Tested::Flaky][index(results[i])];
                let (asked, end) = run(n, oracle);
                prop_assert!(asked.len() <= usize::try_from(most_steps(n)).expect("small"));
                let Step::Found { merge: found, .. } = end else {
                    prop_assert!(false, "{end:?}");
                    return;
                };
                let m = group(n).iter().position(|c| *c == found).expect("a merge of the group");
                prop_assert!(m + 1 == n || oracle(m) != Tested::Passed);
                prop_assert!(m == 0 || asked.contains(&(m - 1)) && oracle(m - 1) == Tested::Passed);
            })
            .check();
        }

        /// Results recorded in any order, twice or late, of a job that broke at `k`: the next step is a
        /// merge still in doubt, or `k` itself, and never a contradiction. And any results at all, the
        /// disagreeing ones included, give the same step recorded forward or backward.
        #[test]
        fn replayed_results_in_any_order_agree() {
            let noise = gens::vec(gens::tuple((gens::u64_range(0..=39), gens::u64_range(0..=2))), 0..=20);
            let case = gens::tuple((gens::u64_range(1..=40), gens::u64_range(0..=39), gens::vec(gens::u64_range(0..=39), 0..=60), noise));
            property(case, |_cx, (n, k, order, noise): (u64, u64, Vec<u64>, Vec<(u64, u64)>)| {
                let n = index(n);
                let k = index(k) % n;
                let results: Vec<(usize, Tested)> = order
                    .iter()
                    .map(|i| index(*i) % n)
                    .map(|i| (i, if i < k { Tested::Passed } else { Tested::Failed }))
                    .chain(noise.iter().map(|(i, r)| (index(*i) % n, [Tested::Passed, Tested::Failed, Tested::Flaky][index(*r)])))
                    .collect();
                let (mut forward, mut backward) =
                    (Bisect::new(group(n), false).expect("a group"), Bisect::new(group(n), false).expect("a group"));
                for (i, tested) in &results {
                    forward.record(&merge(*i), *tested).expect("in the group");
                }
                for (i, tested) in results.iter().rev() {
                    backward.record(&merge(*i), *tested).expect("in the group");
                }
                prop_assert_eq!(forward.step(&red()), backward.step(&red()));
                let mut bisect = Bisect::new(group(n), false).expect("a group");
                let mut known = vec![false; n];
                for i in order.into_iter().map(|i| index(i) % n) {
                    bisect.record(&merge(i), if i < k { Tested::Passed } else { Tested::Failed }).expect("in the group");
                    known[i] = true;
                }
                match bisect.step(&red()) {
                    Step::Found { merge: found, flaky, .. } => {
                        prop_assert_eq!(found, merge(k));
                        prop_assert!(!flaky);
                    }
                    Step::Dispatch(dispatch) => {
                        let i = group(n).iter().position(|c| *c == dispatch.at).expect("a merge of the group");
                        prop_assert!(!known[i], "merge {i} was already tested");
                    }
                    Step::Contradicted { at } => prop_assert!(false, "contradicted at {at:?}"),
                }
            })
            .check();
        }
    }
}

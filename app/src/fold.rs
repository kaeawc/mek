//! Attention is the budget (PRODUCT.md, Notifications): a list the operator can't finish is not
//! actionable. Every surface starts folded to what needs a person, ranks those, keeps at most a
//! budget of them on screen, and folds the rest into one line per cause or kind, saying how many
//! and why. Raw activity is one step away, never the default.
//!
//! These are pure functions over indices, so each surface keeps its own data and the folding has
//! one home. The groupings and the ranking stand in for tot until it is wired.

/// What a surface says about one entry of its list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Needs a person. Lower ranks come first.
    Decide(u32),
    /// Doesn't: folds into the group `group`, which says `why` it was folded.
    Fold { group: &'static str, why: &'static str },
}

/// One folded line: a group of entries that need no one, or decisions past the budget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub group: &'static str,
    pub why: &'static str,
    /// Indices into the list, in list order.
    pub members: Vec<usize>,
}

/// A list, folded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folded {
    /// The decisions on screen, best first: at most the budget.
    pub shown: Vec<usize>,
    /// Decisions past the budget, best first.
    pub over: Vec<usize>,
    /// The folded groups, largest first; ties keep the order they were first seen.
    pub groups: Vec<Group>,
}

impl Folded {
    /// Lays the list out for `fit` rows: when every item fits, all show, groups included, and
    /// nothing folds; otherwise the decisions that fit beside one line per group, then "N more".
    pub fn fit(mut self, fit: usize) -> Self {
        let all = self.shown.len() + self.over.len() + self.groups.iter().map(|g| g.members.len()).sum::<usize>();
        if all <= fit.max(BUDGET) {
            self.shown.append(&mut self.over);
            for g in self.groups.drain(..) {
                self.shown.extend(g.members);
            }
            return self;
        }
        let decide = self.shown.len() + self.over.len();
        let n = cut_for(decide, fit.saturating_sub(self.groups.len()));
        let mut shown = std::mem::take(&mut self.shown);
        shown.append(&mut self.over);
        self.over = shown.split_off(n.min(shown.len()));
        self.shown = shown;
        self
    }

    /// How many entries are folded away, decisions past the budget included.
    pub fn folded(&self) -> usize {
        self.over.len() + self.groups.iter().map(|g| g.members.len()).sum::<usize>()
    }

    /// How many entries were handled without anyone: everything in a group.
    pub fn handled(&self) -> usize {
        self.groups.iter().map(|g| g.members.len()).sum()
    }
}

/// Folds `n` entries: the decisions, ranked, up to `budget`; the rest into groups.
pub fn fold(n: usize, budget: usize, class: impl Fn(usize) -> Class) -> Folded {
    let mut decide: Vec<(u32, usize)> = Vec::new();
    let mut groups: Vec<Group> = Vec::new();
    for i in 0..n {
        match class(i) {
            Class::Decide(rank) => decide.push((rank, i)),
            Class::Fold { group, why } => match groups.iter_mut().find(|g| g.group == group) {
                Some(g) => g.members.push(i),
                None => groups.push(Group { group, why, members: vec![i] }),
            },
        }
    }
    // Stable: equal ranks keep list order, and equal-sized groups keep first-seen order.
    decide.sort_by_key(|&(rank, i)| (rank, i));
    groups.sort_by_key(|g| std::cmp::Reverse(g.members.len()));
    let cut = budget.min(decide.len());
    let over = decide.split_off(cut);
    Folded { shown: decide.into_iter().map(|(_, i)| i).collect(), over: over.into_iter().map(|(_, i)| i).collect(), groups }
}

/// Entries with the same cause are one item: one bad merge that turned 40 runs red, one advisory
/// across many repositories, one burst of flaky failures. Returns the clusters in the order their
/// first entry appears; an entry with no cause is a cluster of its own.
pub fn by_cause(n: usize, cause: impl Fn(usize) -> Option<&'static str>) -> Vec<Vec<usize>> {
    let mut out: Vec<(Option<&'static str>, Vec<usize>)> = Vec::new();
    for i in 0..n {
        match cause(i) {
            Some(c) => match out.iter_mut().find(|(k, _)| *k == Some(c)) {
                Some((_, v)) => v.push(i),
                None => out.push((Some(c), vec![i])),
            },
            None => out.push((None, vec![i])),
        }
    }
    out.into_iter().map(|(_, v)| v).collect()
}

/// The line under a list folded to what needs action: a count; why is a step in.
pub fn more_line(n: usize) -> String {
    format!("{n} more")
}

/// What the fold took away, said once at the top.
pub fn summary(f: &Folded) -> String {
    match f.handled() {
        0 => "nothing folded".to_string(),
        n => format!("folded by tot: {n} handled without you"),
    }
}

/// Items before a fold where the window is short: a phone, or a short window (owner,
/// 2026-12-17). Taller windows show what fits (`ui::budget`).
pub const BUDGET: usize = 3;

/// How many of `n` ranked items show when `fit` rows fit: all when they fit, else one fewer than
/// fit so the "N more" line has its row; never fewer than `BUDGET`.
pub fn cut_for(n: usize, fit: usize) -> usize {
    let fit = fit.max(BUDGET);
    if n <= fit { n } else { (fit - 1).max(BUDGET) }
}

impl Folded {
    /// Shows the first `budget` decisions; the rest go over, still in rank order.
    pub fn cut(mut self, budget: usize) -> Self {
        if self.shown.len() > budget {
            let mut over = self.shown.split_off(budget);
            over.append(&mut self.over);
            self.over = over;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MERGED: Class = Class::Fold { group: "merged", why: "green without you" };
    const RED: Class = Class::Fold { group: "red", why: "an agent is fixing it" };

    #[test]
    fn decisions_rank_and_stop_at_the_budget() {
        let ranks = [5, 1, 3, 1, 9];
        let f = fold(5, 3, |i| Class::Decide(ranks[i]));
        assert_eq!(f.shown, vec![1, 3, 2]);
        assert_eq!(f.over, vec![0, 4]);
        assert!(f.groups.is_empty());
        assert_eq!(f.folded(), 2);
    }

    #[test]
    fn the_rest_folds_by_group_largest_first() {
        let f = fold(6, 7, |i| match i {
            0 => Class::Decide(0),
            1 | 3 => RED,
            _ => MERGED,
        });
        assert_eq!(f.shown, vec![0]);
        assert_eq!(f.groups.len(), 2);
        assert_eq!(f.groups[0].group, "merged");
        assert_eq!(f.groups[0].members, vec![2, 4, 5]);
        assert_eq!(f.groups[1].members, vec![1, 3]);
        assert_eq!(f.handled(), 5);
        assert_eq!(summary(&f), "folded by tot: 5 handled without you");
    }

    #[test]
    fn equal_groups_keep_the_order_they_were_seen() {
        let f = fold(4, 7, |i| if i % 2 == 0 { RED } else { MERGED });
        assert_eq!(f.groups.iter().map(|g| g.group).collect::<Vec<_>>(), vec!["red", "merged"]);
    }

    #[test]
    fn nothing_to_fold_says_so() {
        let f = fold(0, 7, |_| MERGED);
        assert_eq!(f, Folded::default());
        assert_eq!(summary(&f), "nothing folded");
    }

    #[test]
    fn one_cause_is_one_item() {
        let causes = [Some("main red after #411"), None, Some("main red after #411"), Some("advisory"), None];
        let c = by_cause(5, |i| causes[i]);
        assert_eq!(c, vec![vec![0, 2], vec![1], vec![3], vec![4]]);
    }

    #[test]
    fn what_fits_shows_and_a_fold_takes_a_row() {
        assert_eq!(cut_for(5, 3), 3, "short: three, then the fold");
        assert_eq!(cut_for(3, 3), 3, "three fit: no fold");
        assert_eq!(cut_for(9, 12), 9, "everything fits: no fold");
        assert_eq!(cut_for(20, 12), 11, "one row for \"9 more\"");
        assert_eq!(cut_for(20, 1), 3, "never fewer than three");
    }

    #[test]
    fn when_all_fits_nothing_folds() {
        let f = fold(6, usize::MAX, |i| if i < 2 { Class::Decide(0) } else { MERGED }).fit(10);
        assert_eq!(f.shown.len(), 6);
        assert!(f.over.is_empty() && f.groups.is_empty());
        let f = fold(30, usize::MAX, |i| if i < 8 { Class::Decide(0) } else { MERGED }).fit(6);
        assert_eq!((f.shown.len(), f.over.len(), f.groups.len()), (4, 4, 1), "a row each for the group and the fold");
    }

    #[test]
    fn cutting_keeps_rank_order() {
        let f = fold(6, usize::MAX, |i| Class::Decide(i as u32)).cut(2);
        assert_eq!(f.shown, vec![0, 1]);
        assert_eq!(f.over, vec![2, 3, 4, 5]);
    }

    #[test]
    fn a_short_window_shows_three() {
        assert_eq!(cut_for(12, BUDGET), 3);
        assert_eq!(more_line(12), "12 more");
    }

    /// Every entry ends up in exactly one place, whatever the classes and budget.
    #[test]
    fn every_entry_lands_once() {
        for n in 0..40 {
            for budget in 0..9 {
                let f = fold(n, budget, |i| match i % 5 {
                    0 | 3 => Class::Decide((i * 7 % 11) as u32),
                    1 => RED,
                    _ => MERGED,
                });
                let mut all: Vec<usize> =
                    f.shown.iter().chain(&f.over).copied().chain(f.groups.iter().flat_map(|g| g.members.clone())).collect();
                all.sort_unstable();
                assert_eq!(all, (0..n).collect::<Vec<_>>());
                assert!(f.shown.len() <= budget);
            }
        }
    }
}

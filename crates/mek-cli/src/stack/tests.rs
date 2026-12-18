use super::*;

fn id(n: u64) -> ChangeId {
    ChangeId::new(&format!("c{n}")).expect("a change id")
}

fn commit(n: u64) -> CommitId {
    CommitId::new(&format!("{n:040x}")).expect("a commit id")
}

/// A branch: change ids and commits, bottom first.
fn branch(of: &[(u64, u64)]) -> Vec<(ChangeId, CommitId)> {
    of.iter().map(|&(c, k)| (id(c), commit(k))).collect()
}

fn patchsets(stack: &Stack) -> Vec<(ChangeId, u32)> {
    stack.open().iter().map(|cr| (cr.change.clone(), cr.patchset)).collect()
}

fn whys(restack: &Restack) -> Vec<Why> {
    restack.open.iter().map(|(_, why)| *why).collect()
}

#[test]
fn three_commits_are_three_crs_that_land_in_order() {
    let mut stack = Stack::new();
    let pushed = stack.push(&branch(&[(1, 11), (2, 12), (3, 13)])).expect("pushed");
    assert_eq!(whys(&pushed), [Why::New; 3]);
    assert_eq!(
        stack.open().iter().map(|cr| cr.below.clone()).collect::<Vec<_>>(),
        [Below::Base, Below::Change(id(1)), Below::Change(id(2))]
    );
    assert_eq!(stack.land(&id(2)), Err(StackError::NotBottom { change: id(2), below: id(1) }));
    assert_eq!(stack.land(&id(3)), Err(StackError::NotBottom { change: id(3), below: id(2) }));
    for n in 1..=3 {
        assert_eq!(stack.next_to_land().map(|cr| cr.change.clone()), Some(id(n)));
        stack.land(&id(n)).expect("the bottom lands");
        assert_eq!(stack.open().first().map(|cr| &cr.below), (n < 3).then_some(&Below::Base));
    }
    assert_eq!(stack.landed().iter().map(|cr| cr.change.clone()).collect::<Vec<_>>(), [id(1), id(2), id(3)]);
    assert_eq!(stack.land(&id(1)), Err(StackError::NotOpen(id(1))));
}

#[test]
fn amending_a_lower_cr_restacks_the_ones_above_it() {
    let mut stack = Stack::new();
    stack.push(&branch(&[(1, 11), (2, 12), (3, 13)])).expect("pushed");
    let pushed = stack.push(&branch(&[(1, 11), (2, 22), (3, 23)])).expect("pushed");
    assert_eq!(whys(&pushed), [Why::Unchanged, Why::Amended, Why::Restacked]);
    assert_eq!(patchsets(&stack), [(id(1), 1), (id(2), 2), (id(3), 2)]);
}

#[test]
fn reordering_restacks_from_the_lowest_moved_cr() {
    let mut stack = Stack::new();
    stack.push(&branch(&[(1, 11), (2, 12), (3, 13)])).expect("pushed");
    let pushed = stack.push(&branch(&[(2, 22), (1, 21), (3, 23)])).expect("pushed");
    assert_eq!(whys(&pushed), [Why::Restacked; 3]);
    assert_eq!(stack.open()[1].below, Below::Change(id(2)));
}

#[test]
fn a_cr_left_out_is_dropped_and_can_open_again() {
    let mut stack = Stack::new();
    stack.push(&branch(&[(1, 11), (2, 12), (3, 13)])).expect("pushed");
    let pushed = stack.push(&branch(&[(1, 11), (3, 23)])).expect("pushed");
    assert_eq!((whys(&pushed), pushed.dropped), (vec![Why::Unchanged, Why::Restacked], vec![id(2)]));
    assert_eq!(stack.find(&id(2)).map(|(cr, state)| (cr.patchset, state)), Some((1, State::Dropped)));
    let pushed = stack.push(&branch(&[(1, 11), (2, 12), (3, 33)])).expect("pushed");
    assert_eq!(whys(&pushed), [Why::Unchanged, Why::Reopened, Why::Restacked]);
    // The same commit on the same CR as when it was dropped: the same patchset.
    assert_eq!(patchsets(&stack), [(id(1), 1), (id(2), 1), (id(3), 3)]);
    assert_eq!(stack.dropped(), []);
}

#[test]
fn a_landed_cr_at_the_bottom_of_a_push_is_passed_over() {
    let mut stack = Stack::new();
    stack.push(&branch(&[(1, 11), (2, 12)])).expect("pushed");
    stack.land(&id(1)).expect("landed");
    // The branch isn't rebased yet: the one above keeps its patchset.
    let pushed = stack.push(&branch(&[(1, 11), (2, 12)])).expect("pushed");
    assert_eq!(pushed.open, [(id(2), Why::Unchanged)]);
    assert_eq!(stack.push(&branch(&[(1, 31), (2, 12)])), Err(StackError::LandedChanged(id(1))));
    assert_eq!(stack.push(&branch(&[(2, 12), (1, 11)])), Err(StackError::LandedAbove { landed: id(1), open: id(2) }));
}

#[test]
fn a_change_id_twice_is_refused_and_changes_nothing() {
    let mut stack = Stack::new();
    stack.push(&branch(&[(1, 11)])).expect("pushed");
    let before = stack.clone();
    assert_eq!(stack.push(&branch(&[(2, 12), (2, 13)])), Err(StackError::Twice(id(2))));
    assert_eq!(stack, before);
}

/// The review's sequence: a dropped CR pushed again on the base, after the one it sat on landed,
/// with the same commit, keeps its patchset like the CR above a landed one does.
#[test]
fn a_dropped_cr_reopened_on_the_base_after_the_one_below_landed_keeps_its_patchset() {
    let mut stack = Stack::new();
    stack.push(&branch(&[(1, 11), (2, 12), (3, 13)])).expect("pushed");
    stack.push(&branch(&[(1, 11), (3, 23)])).expect("2 dropped");
    stack.land(&id(1)).expect("landed");
    let pushed = stack.push(&branch(&[(1, 11), (2, 12)])).expect("pushed");
    assert_eq!(pushed.open, [(id(2), Why::Reopened)]);
    assert_eq!(patchsets(&stack), [(id(2), 1)]);
    assert_eq!(stack.dropped().iter().map(|cr| cr.change.clone()).collect::<Vec<_>>(), [id(3)]);
}

#[test]
fn a_push_over_the_limit_is_refused_and_changes_nothing() {
    let mut stack = Stack::new();
    stack.push(&branch(&[(1, 11), (2, 12)])).expect("pushed");
    let before = stack.clone();
    let big: Vec<(u64, u64)> = (0..=MAX_STACK as u64).map(|n| (n + 10, n + 10)).collect();
    assert_eq!(stack.push(&branch(&big)), Err(StackError::TooManyCommits { got: MAX_STACK + 1, max: MAX_STACK }));
    assert_eq!(stack, before);
}

#[test]
fn a_push_of_the_most_is_accepted() {
    let mut stack = Stack::new();
    let big: Vec<(u64, u64)> = (0..MAX_STACK as u64).map(|n| (n + 10, n + 10)).collect();
    stack.push(&branch(&big)).expect("pushed");
    assert_eq!(stack.open().len(), MAX_STACK);
    // The same again, with every commit new: each is restacked or amended, none is dropped.
    let again: Vec<(u64, u64)> = big.iter().map(|&(c, k)| (c, k + 10_000)).collect();
    assert_eq!(stack.push(&branch(&again)).expect("pushed").dropped, []);
    assert_eq!(stack.open().iter().map(|cr| cr.patchset).max(), Some(2));
}

#[test]
fn what_landed_and_what_was_dropped_is_kept_only_to_a_limit() {
    let mut stack = Stack::new();
    let ids = |from: usize| -> Vec<(u64, u64)> { (from..from + MAX_STACK).map(|n| (n as u64, n as u64)).collect() };
    let rounds = MAX_HISTORY / MAX_STACK + 2;
    for round in 0..rounds {
        stack.push(&branch(&ids(round * MAX_STACK))).expect("pushed");
    }
    // Everything but the last round was dropped; the oldest were forgotten.
    stack.push(&[]).expect("emptied");
    assert_eq!(stack.dropped().len(), MAX_HISTORY);
    assert_eq!(stack.dropped().last().map(|cr| cr.change.clone()), Some(id((rounds * MAX_STACK - 1) as u64)));
    assert_eq!(stack.find(&id(0)), None);
    // Landed: the same bound.
    let mut stack = Stack::new();
    for round in 0..rounds {
        stack.push(&branch(&ids(round * MAX_STACK))).expect("pushed");
        for _ in 0..MAX_STACK {
            let bottom = stack.next_to_land().map(|cr| cr.change.clone()).expect("one open");
            stack.land(&bottom).expect("landed");
        }
    }
    assert_eq!(stack.landed().len(), MAX_HISTORY);
    assert_eq!(stack.find(&id(0)), None);
}

fn built() -> Stack {
    let mut stack = Stack::new();
    stack.push(&branch(&[(1, 11), (2, 12), (3, 13)])).expect("pushed");
    stack.push(&branch(&[(1, 11), (3, 23)])).expect("pushed");
    stack.land(&id(1)).expect("landed");
    stack
}

#[test]
fn a_stack_round_trips_through_json_and_parts() {
    let stack = built();
    let json = serde_json::to_string(&stack).expect("written");
    assert_eq!(serde_json::from_str::<Stack>(&json).expect("read"), stack);
    assert_eq!(Stack::from_parts(stack.clone().into_parts()), Ok(stack.clone()));
    assert!(json.contains("\"version\":1"), "{json}");
}

#[test]
fn an_inconsistent_stored_stack_is_refused() {
    let parts = built().into_parts();
    let mut bad = parts.clone();
    bad.version = 2;
    assert_eq!(Stack::from_parts(bad), Err(StackError::Version(2)));
    let mut bad = parts.clone();
    bad.open[0].patchset = 0;
    assert!(matches!(Stack::from_parts(bad), Err(StackError::Inconsistent(_))));
    let mut bad = parts.clone();
    bad.dropped.push(bad.open[0].clone());
    assert!(matches!(Stack::from_parts(bad), Err(StackError::Inconsistent(_))));
    let mut bad = parts.clone();
    bad.open[0].below = Below::Change(id(9));
    assert!(matches!(Stack::from_parts(bad), Err(StackError::Inconsistent(_))));
    let mut bad = parts.clone();
    bad.open[0].below = Below::Change(bad.open[0].change.clone());
    assert!(matches!(Stack::from_parts(bad), Err(StackError::Inconsistent(_))));
    let mut bad = parts.clone();
    bad.landed[0].below = Below::Change(id(9));
    assert_eq!(Stack::from_parts(bad), Err(StackError::Inconsistent("a landed change isn't on the base")));
    let mut bad = parts.clone();
    let mut gone = bad.open.pop().expect("an open CR");
    gone.below = Below::Change(bad.landed[0].change.clone());
    bad.dropped.push(gone);
    assert_eq!(Stack::from_parts(bad), Err(StackError::Inconsistent("a dropped change sits on a landed one")));
    let mut bad = parts;
    bad.landed = vec![bad.landed[0].clone(); MAX_HISTORY + 1];
    assert!(matches!(Stack::from_parts(bad), Err(StackError::Inconsistent(_))));
    let json = serde_json::to_string(&built()).expect("written").replace("\"c3\"", "\"c 3\"");
    assert!(serde_json::from_str::<Stack>(&json).is_err());
}

#[test]
fn ids_are_taken_only_in_their_form() {
    assert!(ChangeId::new("kpqvunwxzslmyrtoqnkvlwzxsypqutmr").is_some());
    assert!(ChangeId::new("I8473b95934b5732ac55d26311a706c9c2bde9940").is_some());
    for bad in ["", "a b", "a-b", "é", &"a".repeat(ChangeId::MAX + 1)] {
        assert_eq!(ChangeId::new(bad), None, "{bad}");
    }
    assert!(CommitId::new(&"a".repeat(64)).is_some());
    for bad in ["", &"a".repeat(39), &"A".repeat(40), &"g".repeat(40), &"a".repeat(41)] {
        assert_eq!(CommitId::new(bad), None, "{bad}");
    }
}

mod props {
    use super::*;
    use tear_pbt::prelude::*;
    use tear_pbt::property;

    /// The branch a person has, as change and commit numbers, and what they did to it.
    struct Person {
        branch: Vec<(u64, u64)>,
        next: u64,
    }

    impl Person {
        fn fresh(&mut self) -> u64 {
            self.next += 1;
            self.next
        }

        /// Gives every commit from `from` up a new id, as a rebase does.
        fn rebase_from(&mut self, from: usize) {
            for at in from..self.branch.len() {
                self.branch[at].1 = self.fresh();
            }
        }
    }

    /// Each CR sits on the one before it, so following what is below ends at the base, and every
    /// change id ever pushed is in exactly one list.
    fn check_shape(stack: &Stack, ever: &[ChangeId]) -> Result<(), String> {
        for (at, cr) in stack.open().iter().enumerate() {
            let want = at.checked_sub(1).map_or(Below::Base, |i| Below::Change(stack.open()[i].change.clone()));
            if cr.below != want {
                return Err(format!("{} sits on {:?}, not {want:?}", cr.change, cr.below));
            }
            let mut walked = 0;
            let mut on = &cr.below;
            while let Below::Change(below) = on {
                walked += 1;
                if walked > stack.open().len() {
                    return Err(format!("a cycle above {}", cr.change));
                }
                on = &stack.find(below).ok_or("below a change mek doesn't know")?.0.below;
            }
        }
        let all: Vec<&ChangeId> = stack.open().iter().chain(stack.landed()).chain(stack.dropped()).map(|cr| &cr.change).collect();
        for change in ever {
            let times = all.iter().filter(|c| **c == change).count();
            if times != 1 {
                return Err(format!("{change} is there {times} times"));
            }
        }
        if all.len() != ever.len() {
            return Err(format!("{} change ids, {} pushed", all.len(), ever.len()));
        }
        Ok(())
    }

    /// What a push did, stated from the stacks before and after it and the push alone.
    fn check_push(before: &Stack, stack: &Stack, pushed: &[(ChangeId, CommitId)], restack: &Restack) {
        // The open list is the push less what landed at the bottom, in push order.
        let want_open: Vec<&ChangeId> =
            pushed.iter().map(|(c, _)| c).filter(|c| !matches!(before.find(c), Some((_, State::Landed)))).collect();
        let got_open: Vec<&ChangeId> = stack.open().iter().map(|cr| &cr.change).collect();
        prop_assert!(got_open == want_open, "open is {got_open:?}, the push says {want_open:?}");
        let want_dropped: Vec<&ChangeId> =
            before.open().iter().map(|cr| &cr.change).filter(|c| !pushed.iter().any(|(p, _)| p == *c)).collect();
        let got_dropped: Vec<&ChangeId> = restack.dropped.iter().collect();
        prop_assert!(got_dropped == want_dropped, "dropped {got_dropped:?}, not {want_dropped:?}");
        prop_assert!(restack.open.len() == stack.open().len(), "the restack and the stack differ in length");
        for (at, (cr, (change, why))) in stack.open().iter().zip(&restack.open).enumerate() {
            prop_assert!(cr.change == *change, "the restack names {change} for {}", cr.change);
            let old = before.find(&cr.change);
            let kept = old.is_some_and(|(old, _)| old.commit == cr.commit && old.below == cr.below);
            // A patchset is the old one when commit and below are the same, one more otherwise.
            let want_patchset = old.map_or(1, |(old, _)| if kept { old.patchset } else { old.patchset + 1 });
            prop_assert!(cr.patchset == want_patchset, "{} has patchset {}, not {want_patchset}", cr.change, cr.patchset);
            // Why, from the states before and after alone: the CR below it has a new patchset.
            let below_new = at
                .checked_sub(1)
                .and_then(|i| stack.open().get(i))
                .is_some_and(|b| before.find(&b.change).is_none_or(|(old, _)| old.patchset != b.patchset));
            let want = match old {
                None => Why::New,
                Some((_, State::Dropped)) => Why::Reopened,
                Some(_) if kept => Why::Unchanged,
                Some((old, _)) if old.below != cr.below || below_new => Why::Restacked,
                Some(_) => Why::Amended,
            };
            prop_assert!(*why == want, "{} is {why:?}, not {want:?}", cr.change);
        }
    }

    /// Whatever a person does to their branch and whatever lands: the shape holds, a CR lands only
    /// when everything below it has, a CR keeps its patchset exactly when its commit and the CR below
    /// it are the same, and a refused push or landing changes nothing.
    #[test]
    fn a_stack_keeps_its_shape_and_lands_bottom_up() {
        let doings = gens::vec(gens::u64_range(0..=u64::from(u32::MAX)), 0..=60);
        property((doings,), |_cx, (doings,): (Vec<u64>,)| -> Result<(), String> {
            let mut stack = Stack::new();
            let mut person = Person { branch: Vec::new(), next: 1_000 };
            let mut ever: Vec<ChangeId> = Vec::new();
            for doing in doings {
                let len = person.branch.len().max(1);
                let at = usize::try_from(doing / 16).unwrap_or(0) % len;
                let before = stack.clone();
                match doing % 16 {
                    0..=2 => {
                        let change = person.fresh();
                        let k = person.fresh();
                        person.branch.push((change, k));
                    }
                    3 | 4 if at < person.branch.len() => {
                        person.rebase_from(at);
                    }
                    5 if at + 1 < person.branch.len() => {
                        person.branch.swap(at, at + 1);
                        person.rebase_from(at);
                    }
                    6 if at < person.branch.len() => {
                        person.branch.remove(at);
                        person.rebase_from(at);
                    }
                    7 | 8 => {
                        // Lands the bottom, or tries one above it.
                        let Some(cr) = stack.open().get(at).cloned() else { continue };
                        let landed = stack.land(&cr.change);
                        prop_assert!(landed.is_ok() == (at == 0), "landing {} at {at}: {landed:?}", cr.change);
                        if landed.is_err() {
                            prop_assert!(stack == before, "a refused landing changed the stack");
                        } else if doing % 32 < 16 {
                            // Rebased onto the base, without it.
                            person.branch.retain(|(c, _)| id(*c) != cr.change);
                            person.rebase_from(0);
                        }
                        check_shape(&stack, &ever).map_err(|e| format!("after landing: {e}"))?;
                        continue;
                    }
                    9 => {
                        // Pushes a CR that had landed or was dropped back on top, as it was.
                        let old = stack.landed().iter().chain(stack.dropped()).nth(at).cloned();
                        let Some(old) = old else { continue };
                        let n = old.change.as_str()[1..].parse().expect("ours");
                        let k = u64::from_str_radix(old.commit.as_str(), 16).expect("ours");
                        if !person.branch.iter().any(|(c, _)| *c == n) {
                            person.branch.push((n, k));
                        }
                    }
                    10 if at < person.branch.len() => {
                        // The same change id on two commits.
                        let twin = (person.branch[at].0, person.fresh());
                        person.branch.push(twin);
                    }
                    _ => {}
                }
                let pushed = branch(&person.branch);
                match stack.push(&pushed) {
                    Ok(restack) => {
                        for (change, _) in &pushed {
                            if !ever.contains(change) {
                                ever.push(change.clone());
                            }
                        }
                        check_push(&before, &stack, &pushed, &restack);
                    }
                    Err(e) => {
                        prop_assert!(stack == before, "a refused push changed the stack: {e}");
                        // The person mends the branch: a twin goes, a landed commit is rebased away.
                        person.branch.retain(|(c, _)| !matches!(before.find(&id(*c)), Some((_, State::Landed))));
                        let mut seen = Vec::new();
                        person.branch.retain(|(c, _)| {
                            !seen.contains(c) && {
                                seen.push(*c);
                                true
                            }
                        });
                    }
                }
                check_shape(&stack, &ever)?;
            }
            Ok(())
        })
        .check();
    }

    /// An id is taken exactly when it has its form, and reads as it was given.
    #[test]
    fn a_change_id_is_taken_as_written() {
        property((gens::string().max_len(80),), |_cx, (text,): (String,)| {
            let fits = (1..=ChangeId::MAX).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric());
            let id = ChangeId::new(&text);
            prop_assert!(id.is_some() == fits, "{text:?}");
            prop_assert!(id.is_none_or(|id| id.as_str() == text && id.to_string() == text));
        })
        .check();
    }
}

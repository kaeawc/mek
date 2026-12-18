//! Split panes: any view beside any other, at any time (owner, 2026-12-17).
//!
//! The layout is a tree. A leaf is a pane showing one view; a split holds two subtrees side by
//! side (`Right`) or one over the other (`Down`), and the share of the first. Splitting a pane
//! puts a copy of its view beside it and focuses the copy; closing a pane gives its space back to
//! its sibling, which takes the parent's place. One pane is focused: the tab list and the keys act
//! on it. One may be maximized, which shows it alone until it is toggled back.
//!
//! These are pure functions of the tree, so the shell only draws it; the tests below and the
//! model test drive it without a window.

/// A pane's id, unique for the life of a layout.
pub type PaneId = u32;

/// Which way a split lays its two sides out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    /// Side by side: the first on the left.
    Right,
    /// One over the other: the first on top.
    Down,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Leaf(PaneId),
    Split { dir: Dir, ratio: f32, a: Box<Node>, b: Box<Node> },
}

/// The smallest share a side of a split can be dragged to.
pub const MIN_RATIO: f32 = 0.2;

/// At most this many panes: past it a pane is too small to read.
pub const MAX_PANES: usize = 6;

/// A layout of panes, each with its view `V`.
#[derive(Clone, Debug)]
pub struct Layout<V> {
    root: Node,
    views: Vec<(PaneId, V)>,
    focus: PaneId,
    max: Option<PaneId>,
    next: PaneId,
}

impl Node {
    fn leaves_into(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Split { a, b, .. } => {
                a.leaves_into(out);
                b.leaves_into(out);
            }
        }
    }

    fn first(&self) -> PaneId {
        match self {
            Node::Leaf(id) => *id,
            Node::Split { a, .. } => a.first(),
        }
    }

    /// Replaces leaf `id` with `with(id)`. Whether it was found.
    fn replace_leaf(&mut self, id: PaneId, with: &dyn Fn(PaneId) -> Node) -> bool {
        match self {
            Node::Leaf(x) if *x == id => {
                *self = with(id);
                true
            }
            Node::Leaf(_) => false,
            Node::Split { a, b, .. } => a.replace_leaf(id, with) || b.replace_leaf(id, with),
        }
    }

    /// Takes leaf `id` out: its parent is replaced by its sibling. The sibling's first pane, or
    /// `None` when `id` is not below this node (or is this node: a root leaf stays).
    fn remove(&mut self, id: PaneId) -> Option<PaneId> {
        let Node::Split { a, b, .. } = self else { return None };
        if **a == Node::Leaf(id) {
            let sib = std::mem::replace(&mut **b, Node::Leaf(id));
            *self = sib;
            return Some(self.first());
        }
        if **b == Node::Leaf(id) {
            let sib = std::mem::replace(&mut **a, Node::Leaf(id));
            *self = sib;
            return Some(self.first());
        }
        a.remove(id).or_else(|| b.remove(id))
    }

    fn at_mut(&mut self, path: &[bool]) -> Option<&mut Node> {
        match path.split_first() {
            None => Some(self),
            Some((side, rest)) => match self {
                Node::Leaf(_) => None,
                Node::Split { a, b, .. } => if *side { b } else { a }.at_mut(rest),
            },
        }
    }

    fn rects_into(&self, r: [f32; 4], out: &mut Vec<(PaneId, [f32; 4])>) {
        match self {
            Node::Leaf(id) => out.push((*id, r)),
            Node::Split { dir: Dir::Right, ratio, a, b } => {
                let w = r[2] * ratio;
                a.rects_into([r[0], r[1], w, r[3]], out);
                b.rects_into([r[0] + w, r[1], r[2] - w, r[3]], out);
            }
            Node::Split { dir: Dir::Down, ratio, a, b } => {
                let h = r[3] * ratio;
                a.rects_into([r[0], r[1], r[2], h], out);
                b.rects_into([r[0], r[1] + h, r[2], r[3] - h], out);
            }
        }
    }
}

impl<V: Clone> Layout<V> {
    /// One pane, focused, showing `view`.
    pub fn new(view: V) -> Self {
        Self { root: Node::Leaf(0), views: vec![(0, view)], focus: 0, max: None, next: 1 }
    }

    pub fn root(&self) -> &Node {
        &self.root
    }

    pub fn focus(&self) -> PaneId {
        self.focus
    }

    pub fn maximized(&self) -> Option<PaneId> {
        self.max
    }

    pub fn len(&self) -> usize {
        self.views.len()
    }

    pub fn is_empty(&self) -> bool {
        self.views.is_empty()
    }

    /// Every pane, in reading order: left before right, top before bottom.
    pub fn leaves(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.root.leaves_into(&mut out);
        out
    }

    /// The panes drawn: the maximized one alone, or all of them.
    pub fn visible(&self) -> Vec<PaneId> {
        match self.max {
            Some(id) => vec![id],
            None => self.leaves(),
        }
    }

    pub fn view(&self, id: PaneId) -> Option<&V> {
        self.views.iter().find(|(x, _)| *x == id).map(|(_, v)| v)
    }

    pub fn view_mut(&mut self, id: PaneId) -> Option<&mut V> {
        self.views.iter_mut().find(|(x, _)| *x == id).map(|(_, v)| v)
    }

    /// Splits the focused pane: a copy of its view goes to its right or under it, at half the
    /// space, and takes the focus. `None` at `MAX_PANES`.
    pub fn split(&mut self, dir: Dir) -> Option<PaneId> {
        if self.len() >= MAX_PANES {
            return None;
        }
        let view = self.view(self.focus)?.clone();
        let new = self.next;
        self.next += 1;
        let found = self.root.replace_leaf(self.focus, &|old| Node::Split {
            dir,
            ratio: 0.5,
            a: Box::new(Node::Leaf(old)),
            b: Box::new(Node::Leaf(new)),
        });
        if !found {
            return None;
        }
        self.views.push((new, view));
        self.focus = new;
        self.max = None;
        Some(new)
    }

    /// Closes pane `id`: its sibling takes the parent's place, and if it had the focus, the
    /// sibling's first pane gets it. The last pane never closes.
    pub fn close(&mut self, id: PaneId) -> bool {
        if self.len() <= 1 || self.view(id).is_none() {
            return false;
        }
        let Some(heir) = self.root.remove(id) else { return false };
        self.views.retain(|(x, _)| *x != id);
        if self.focus == id {
            self.focus = heir;
        }
        if self.max == Some(id) || self.len() == 1 {
            self.max = None;
        }
        true
    }

    /// Maximizes the focused pane, or puts it back. Nothing to do with one pane.
    pub fn toggle_max(&mut self) -> bool {
        if self.len() <= 1 {
            self.max = None;
            return false;
        }
        self.max = if self.max == Some(self.focus) { None } else { Some(self.focus) };
        true
    }

    /// Focuses pane `id`. Focusing another pane while one is maximized shows them all again.
    pub fn set_focus(&mut self, id: PaneId) -> bool {
        if self.view(id).is_none() {
            return false;
        }
        if self.max.is_some_and(|m| m != id) {
            self.max = None;
        }
        self.focus = id;
        true
    }

    /// Moves the focus to the next pane in reading order, or the previous one, wrapping.
    pub fn move_focus(&mut self, forward: bool) -> PaneId {
        let order = self.leaves();
        let at = order.iter().position(|x| *x == self.focus).unwrap_or(0);
        let n = order.len();
        let to = if forward { order[(at + 1) % n] } else { order[(at + n - 1) % n] };
        self.set_focus(to);
        self.focus
    }

    /// Sets the share of the first side of the split at `path` (from the root: `false` is the
    /// first side, `true` the second), kept between `MIN_RATIO` and `1 - MIN_RATIO`.
    pub fn set_ratio(&mut self, path: &[bool], ratio: f32) -> bool {
        match self.root.at_mut(path) {
            Some(Node::Split { ratio: r, .. }) => {
                *r = if ratio.is_finite() { ratio.clamp(MIN_RATIO, 1.0 - MIN_RATIO) } else { 0.5 };
                true
            }
            _ => false,
        }
    }

    /// Where each visible pane is, as `[x, y, w, h]` shares of the panes' area.
    pub fn rects(&self) -> Vec<(PaneId, [f32; 4])> {
        let mut out = Vec::new();
        match self.max {
            Some(id) => out.push((id, [0.0, 0.0, 1.0, 1.0])),
            None => self.root.rects_into([0.0, 0.0, 1.0, 1.0], &mut out),
        }
        out
    }

    /// The layout as a plain tree of views, in reading order, to keep it.
    pub fn tree(&self) -> Tree<V> {
        fn walk<V: Clone>(l: &Layout<V>, n: &Node) -> Option<Tree<V>> {
            Some(match n {
                Node::Leaf(id) => Tree::Pane(l.view(*id)?.clone()),
                Node::Split { dir, ratio, a, b } => {
                    Tree::Split { dir: *dir, ratio: *ratio, a: Box::new(walk(l, a)?), b: Box::new(walk(l, b)?) }
                }
            })
        }
        walk(self, &self.root).unwrap_or_else(|| Tree::Pane(self.views[0].1.clone()))
    }

    /// Builds a layout from a kept tree: its panes in reading order, pane `focus` focused and
    /// pane `max` maximized, counted the same way. Past `MAX_PANES` the rest of the tree is left
    /// out; a focus or maximized pane that isn't there falls back to the first pane and to none.
    pub fn from_tree(tree: Tree<V>, focus: usize, max: Option<usize>) -> Self {
        fn build<V>(t: Tree<V>, views: &mut Vec<(PaneId, V)>) -> Node {
            match t {
                Tree::Pane(v) => {
                    let id = views.len() as PaneId;
                    views.push((id, v));
                    Node::Leaf(id)
                }
                Tree::Split { dir, ratio, a, b } => {
                    let a = build(*a, views);
                    if views.len() >= MAX_PANES {
                        return a;
                    }
                    let b = build(*b, views);
                    let ratio = if ratio.is_finite() { ratio.clamp(MIN_RATIO, 1.0 - MIN_RATIO) } else { 0.5 };
                    Node::Split { dir, ratio, a: Box::new(a), b: Box::new(b) }
                }
            }
        }
        let mut views = Vec::new();
        let root = build(tree, &mut views);
        let ids: Vec<PaneId> = {
            let mut out = Vec::new();
            root.leaves_into(&mut out);
            out
        };
        views.retain(|(id, _)| ids.contains(id));
        let at = |n: usize| ids.get(n).copied();
        let focus = at(focus).unwrap_or(ids[0]);
        let max = max.and_then(at);
        let next = ids.iter().max().map_or(0, |m| m + 1);
        Self { root, views, focus, max, next }
    }
}

/// A layout as a plain tree of views: what a kept session holds.
#[derive(Clone, Debug, PartialEq)]
pub enum Tree<V> {
    Pane(V),
    Split { dir: Dir, ratio: f32, a: Box<Tree<V>>, b: Box<Tree<V>> },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ratios(n: &Node, out: &mut Vec<f32>) {
        if let Node::Split { ratio, a, b, .. } = n {
            out.push(*ratio);
            ratios(a, out);
            ratios(b, out);
        }
    }

    /// What must hold after any sequence of operations.
    fn invariants(l: &Layout<u32>) {
        let leaves = l.leaves();
        let mut sorted = leaves.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), leaves.len(), "every pane is in the tree once: {:?}", l.root);
        let mut ids: Vec<PaneId> = l.views.iter().map(|(x, _)| *x).collect();
        ids.sort_unstable();
        assert_eq!(ids, sorted, "a view for every pane and no other");
        assert!(leaves.contains(&l.focus), "the focus is a pane");
        assert!(l.max.is_none_or(|m| leaves.contains(&m) && l.len() > 1), "the maximized pane is a pane, and not the only one");
        // `toggle_max` relies on it: a maximized pane other than the focused one would maximize
        // again instead of restoring.
        assert!(l.max.is_none_or(|m| m == l.focus), "the maximized pane has the focus");
        assert!(l.len() <= MAX_PANES);
        let mut rs = Vec::new();
        ratios(&l.root, &mut rs);
        assert!(rs.iter().all(|r| (MIN_RATIO..=1.0 - MIN_RATIO).contains(r)), "{rs:?}");
        let area: f32 = l.rects().iter().map(|(_, r)| r[2] * r[3]).sum();
        assert!((area - 1.0).abs() < 1e-4, "the visible panes fill the area: {area}");
    }

    #[test]
    fn split_puts_a_copy_beside_and_focuses_it() {
        let mut l = Layout::new(7u32);
        let b = l.split(Dir::Right).expect("split");
        assert_eq!(l.focus(), b);
        assert_eq!(l.leaves(), vec![0, b]);
        assert_eq!(l.view(b), Some(&7));
        assert_eq!(l.rects(), vec![(0, [0.0, 0.0, 0.5, 1.0]), (b, [0.5, 0.0, 0.5, 1.0])]);
        // The left column split again, down.
        l.set_focus(0);
        let c = l.split(Dir::Down).expect("split");
        assert_eq!(l.leaves(), vec![0, c, b], "reading order: the left column, then the right");
        assert_eq!(l.rects()[1], (c, [0.0, 0.5, 0.5, 0.5]));
        invariants(&l);
    }

    #[test]
    fn close_collapses_the_parent() {
        let mut l = Layout::new(0u32);
        let b = l.split(Dir::Right).expect("split");
        let c = l.split(Dir::Down).expect("split");
        assert!(l.close(c));
        assert_eq!(l.focus(), b, "the sibling takes the focus");
        assert_eq!(
            l.root(),
            &Node::Split { dir: Dir::Right, ratio: 0.5, a: Box::new(Node::Leaf(0)), b: Box::new(Node::Leaf(b)) },
            "the down split is gone, not left with one side"
        );
        assert!(l.close(0));
        assert_eq!(l.root(), &Node::Leaf(b));
        assert!(!l.close(b), "the last pane stays");
        assert_eq!(l.len(), 1);
        invariants(&l);
    }

    #[test]
    fn closing_an_unfocused_pane_keeps_the_focus() {
        let mut l = Layout::new(0u32);
        let b = l.split(Dir::Right).expect("split");
        let c = l.split(Dir::Right).expect("split");
        assert!(l.close(b));
        assert_eq!(l.focus(), c);
        assert_eq!(l.leaves(), vec![0, c]);
        assert!(!l.close(99), "no such pane");
    }

    #[test]
    fn maximize_toggles() {
        let mut l = Layout::new(0u32);
        assert!(!l.toggle_max(), "one pane has nothing to maximize");
        let b = l.split(Dir::Down).expect("split");
        assert!(l.toggle_max());
        assert_eq!(l.maximized(), Some(b));
        assert_eq!(l.visible(), vec![b]);
        assert_eq!(l.rects(), vec![(b, [0.0, 0.0, 1.0, 1.0])]);
        assert!(l.toggle_max());
        assert_eq!(l.maximized(), None);
        assert_eq!(l.visible(), vec![0, b]);
        // Moving the focus away shows every pane again; closing the maximized one does too.
        l.toggle_max();
        l.move_focus(true);
        assert_eq!(l.maximized(), None);
        l.toggle_max();
        assert!(l.close(l.focus()));
        assert_eq!(l.maximized(), None);
    }

    #[test]
    fn focus_moves_in_reading_order_and_wraps() {
        let mut l = Layout::new(0u32);
        let b = l.split(Dir::Right).expect("split");
        l.set_focus(0);
        let c = l.split(Dir::Down).expect("split");
        assert_eq!(l.focus(), c);
        assert_eq!(l.move_focus(true), b);
        assert_eq!(l.move_focus(true), 0, "wraps");
        assert_eq!(l.move_focus(false), b, "and back");
        assert!(!l.set_focus(42));
        assert_eq!(l.focus(), b);
    }

    #[test]
    fn ratios_stay_readable() {
        let mut l = Layout::new(0u32);
        l.split(Dir::Right);
        assert!(l.set_ratio(&[], 0.01));
        assert_eq!(l.rects()[0].1[2], MIN_RATIO);
        assert!(l.set_ratio(&[], f32::NAN));
        assert_eq!(l.rects()[0].1[2], 0.5);
        assert!(!l.set_ratio(&[true], 0.3), "a pane is no split");
    }

    #[test]
    fn panes_stop_at_the_most_that_reads() {
        let mut l = Layout::new(0u32);
        for _ in 1..MAX_PANES {
            assert!(l.split(Dir::Right).is_some());
        }
        assert_eq!(l.split(Dir::Down), None);
        assert_eq!(l.len(), MAX_PANES);
    }

    /// Model test: random sequences of every operation, ids that are no pane among them, with
    /// the invariants after each and an oracle of each pane's view: a split copies the focused
    /// one's, a pane keeps its own through every other operation. A xorshift with fixed seeds,
    /// so a failure repeats.
    #[test]
    fn model_any_sequence_keeps_the_invariants() {
        use std::collections::BTreeMap;
        for seed in 1..=200u64 {
            let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
            let mut next = || {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x
            };
            let mut l = Layout::new(0u32);
            let mut oracle: BTreeMap<PaneId, u32> = BTreeMap::from([(0, 0)]);
            for step in 0..80u32 {
                let leaves = l.leaves();
                let pick = leaves[(next() % leaves.len() as u64) as usize];
                // One time in four, an id that is no pane.
                let any = if next() % 4 == 0 { 100 + (next() % 50) as PaneId } else { pick };
                let real = l.view(any).is_some();
                match next() % 7 {
                    0 => {
                        let (before, from) = (l.len(), l.focus());
                        match l.split(if next() % 2 == 0 { Dir::Right } else { Dir::Down }) {
                            Some(new) => {
                                assert!(before < MAX_PANES);
                                assert_eq!(l.focus(), new);
                                oracle.insert(new, oracle[&from]);
                            }
                            None => assert_eq!(before, MAX_PANES, "a split fails only at the cap"),
                        }
                    }
                    1 => {
                        let (before, focus) = (l.len(), l.focus());
                        let closed = l.close(any);
                        assert_eq!(closed, real && before > 1, "a pane closes unless it is the last or no pane");
                        if closed {
                            oracle.remove(&any);
                        } else {
                            assert_eq!((l.len(), l.focus()), (before, focus), "a refused close changes nothing");
                        }
                    }
                    2 => {
                        l.toggle_max();
                    }
                    3 => {
                        l.move_focus(next() % 2 == 0);
                    }
                    4 => {
                        let focus = l.focus();
                        assert_eq!(l.set_focus(any), real);
                        assert_eq!(l.focus(), if real { any } else { focus });
                    }
                    5 => {
                        // The focused pane's view changes, as a tab chosen there does.
                        let v = step + 1000 * (seed as u32);
                        *l.view_mut(l.focus()).expect("the focused view") = v;
                        oracle.insert(l.focus(), v);
                    }
                    _ => {
                        let depth = (next() % 3) as usize;
                        let path: Vec<bool> = (0..depth).map(|_| next() % 2 == 0).collect();
                        l.set_ratio(&path, (next() % 100) as f32 / 100.0);
                    }
                }
                invariants(&l);
                for id in l.leaves() {
                    assert_eq!(l.view(id), oracle.get(&id), "pane {id} keeps its own view");
                }
                assert_eq!(oracle.len(), l.len());
            }
        }
    }
}

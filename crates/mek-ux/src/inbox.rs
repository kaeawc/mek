//! How the inbox ranks what waits on you: by what your answer unblocks. Agents waiting come first,
//! since an agent stops until you answer; then the merges it holds; then the people waiting on it
//! (PRODUCT.md, "What unblocks most comes first"). The app sorts its decisions by this; `mek inbox
//! list` names the field, and sorts by it once served.

use std::cmp::Ordering;

/// What answering one inbox item unblocks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unblocks {
    /// Agents that wait on the answer.
    pub agents: u32,
    /// Changes that can't merge until it is answered.
    pub merges: u32,
    /// People who wait on it.
    pub people: u32,
}

impl Unblocks {
    pub const fn new(agents: u32, merges: u32, people: u32) -> Self {
        Self { agents, merges, people }
    }

    /// The inbox's order: the item that unblocks more agents first, then more merges, then more
    /// people. Equal items keep the order they came in (sort with a stable sort).
    pub fn rank(&self, other: &Self) -> Ordering {
        (other.agents, other.merges, other.people).cmp(&(self.agents, self.merges, self.people))
    }

    /// The few words a row shows: "unblocks 1 agent and 2 merges". Nothing waits: "nothing waits on it".
    pub fn line(&self) -> String {
        let parts: Vec<String> = [(self.agents, "agent"), (self.merges, "merge"), (self.people, "person")]
            .into_iter()
            .filter(|&(n, _)| n > 0)
            .map(|(n, word)| match (n, word) {
                (1, w) => format!("1 {w}"),
                (n, "person") => format!("{n} people"),
                (n, w) => format!("{n} {w}s"),
            })
            .collect();
        match parts.as_slice() {
            [] => "nothing waits on it".to_string(),
            [one] => format!("unblocks {one}"),
            [rest @ .., last] => format!("unblocks {} and {last}", rest.join(", ")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_rank_before_merges_and_merges_before_people() {
        let mut v =
            [Unblocks::new(0, 3, 0), Unblocks::new(1, 0, 0), Unblocks::new(0, 0, 5), Unblocks::new(1, 2, 0), Unblocks::new(0, 3, 1)];
        v.sort_by(Unblocks::rank);
        assert_eq!(
            v,
            [Unblocks::new(1, 2, 0), Unblocks::new(1, 0, 0), Unblocks::new(0, 3, 1), Unblocks::new(0, 3, 0), Unblocks::new(0, 0, 5)]
        );
    }

    #[test]
    fn the_line_names_what_waits() {
        assert_eq!(Unblocks::new(1, 2, 0).line(), "unblocks 1 agent and 2 merges");
        assert_eq!(Unblocks::new(2, 1, 3).line(), "unblocks 2 agents, 1 merge and 3 people");
        assert_eq!(Unblocks::new(0, 0, 1).line(), "unblocks 1 person");
        assert_eq!(Unblocks::default().line(), "nothing waits on it");
    }
}

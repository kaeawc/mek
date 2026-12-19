//! What an open change waits on. The Changes list groups by it, in this order, so the ones you can
//! move come first (PRODUCT.md, "Changes group by what they wait on"); `mek pr list` names the same
//! group for each change.

/// What a change waits on now. The order is the list's: the variants are declared in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Waits {
    /// A person must act: a review, an approval, an answer to a finding.
    You,
    /// Checks are running or queued.
    Checks,
    /// An agent is writing: a push, a fix, tests.
    Agent,
    /// Green and approved: it lands through the queue.
    Ready,
    /// Landed or closed: kept for a while, folded.
    Settled,
}

impl Waits {
    /// Every group, in the list's order.
    pub const ALL: &'static [Waits] = &[Waits::You, Waits::Checks, Waits::Agent, Waits::Ready, Waits::Settled];

    /// The group's heading.
    pub const fn title(self) -> &'static str {
        match self {
            Waits::You => "Waiting on you",
            Waits::Checks => "Waiting on checks",
            Waits::Agent => "Waiting on agents",
            Waits::Ready => "Ready to land",
            Waits::Settled => "Landed or closed",
        }
    }

    /// The word `mek pr list` gives in its `waitsOn` field.
    pub const fn word(self) -> &'static str {
        match self {
            Waits::You => "you",
            Waits::Checks => "checks",
            Waits::Agent => "agent",
            Waits::Ready => "ready",
            Waits::Settled => "settled",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_groups_are_in_their_order_and_named_once() {
        assert!(Waits::ALL.windows(2).all(|w| w[0] < w[1]), "ALL is in the declared order");
        let mut words: Vec<&str> = Waits::ALL.iter().map(|w| w.word()).collect();
        words.sort_unstable();
        words.dedup();
        assert_eq!(words.len(), Waits::ALL.len());
        assert_eq!(Waits::ALL[0], Waits::You, "what you can move comes first");
    }
}

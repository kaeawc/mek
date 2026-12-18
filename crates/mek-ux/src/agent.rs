//! What an agent is doing, as the Agents list shows it, and the list's order: the agents that wait
//! on you first, then those waiting on someone else, then those at work; idle ones last (PRODUCT.md,
//! "Agents say what they are doing"). `mek access agents` gives the same `waitsOn`.

/// Where an agent stands now. The order is the list's: the variants are declared in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Now {
    /// It stopped until you answer: a review, an approval, a question.
    WaitsOnYou,
    /// It waits on another person or agent.
    WaitsOnOther,
    /// It is working.
    Working,
    /// Nothing to do.
    Idle,
}

impl Now {
    /// The word `mek access agents` gives in its `waitsOn` field.
    pub const fn word(self) -> &'static str {
        match self {
            Now::WaitsOnYou => "you",
            Now::WaitsOnOther => "other",
            Now::Working => "nobody",
            Now::Idle => "idle",
        }
    }
}

/// A grant in words: what it lets the agent do and where. "May push and open changes in ledger and
/// gateway."
pub fn grant_words(may: &[&str], repos: &[&str]) -> String {
    format!("May {} in {}.", list(may), list(repos))
}

fn list(items: &[&str]) -> String {
    match items {
        [] => "nothing".to_string(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_on_you_comes_first_and_idle_last() {
        let mut v = [Now::Idle, Now::Working, Now::WaitsOnYou, Now::WaitsOnOther];
        v.sort();
        assert_eq!(v, [Now::WaitsOnYou, Now::WaitsOnOther, Now::Working, Now::Idle]);
    }

    #[test]
    fn a_grant_reads_as_a_sentence() {
        assert_eq!(grant_words(&["push", "open changes"], &["ledger"]), "May push and open changes in ledger.");
        assert_eq!(grant_words(&["comment"], &["ledger", "gateway", "site"]), "May comment in ledger, gateway and site.");
    }
}

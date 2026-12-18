//! A repository's health as the Repositories list shows it, and the list's order: a red main
//! first, then what waits on you, then where agents work; the quiet ones last (PRODUCT.md,
//! "Repositories lead with what is wrong"). `mek search repos` gives the same fields.

use std::cmp::Ordering;

/// What the list says about one repository.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Health {
    /// Its main is red.
    pub red: bool,
    /// Who is fixing a red main, if anyone: an agent or a person.
    pub on_it: Option<&'static str>,
    /// Changes in it that wait on you.
    pub waits_on_you: u32,
    /// Agents working in it now.
    pub agents: u32,
    /// What it spent today, in cents.
    pub spend_cents: u32,
}

impl Health {
    /// Green, nothing waits on you, no agent at work: it can fold.
    pub const fn quiet(&self) -> bool {
        !self.red && self.waits_on_you == 0 && self.agents == 0
    }

    /// The list's order: red mains first, then more waiting on you, then more agents at work.
    /// Equal ones keep the order they came in (sort with a stable sort).
    pub fn rank(&self, other: &Self) -> Ordering {
        (other.red, other.waits_on_you, other.agents).cmp(&(self.red, self.waits_on_you, self.agents))
    }

    /// One line of what matters, in words: "main red · waaagh-ops is on it · 2 changes wait on you".
    pub fn line(&self) -> String {
        let mut parts = Vec::new();
        if self.red {
            parts.push(match self.on_it {
                Some(who) => format!("main red · {who} is on it"),
                None => "main red · nobody is on it".to_string(),
            });
        }
        match self.waits_on_you {
            0 => {}
            1 => parts.push("1 change waits on you".to_string()),
            n => parts.push(format!("{n} changes wait on you")),
        }
        match self.agents {
            0 => {}
            1 => parts.push("1 agent working".to_string()),
            n => parts.push(format!("{n} agents working")),
        }
        if parts.is_empty() {
            parts.push("green and quiet".to_string());
        }
        parts.join(" · ")
    }

    /// A repository's overview asks this first (PRODUCT.md): main's state and who is on it, then
    /// how many decisions wait on you there: "ledger's main is red and waaagh-ops is on it; 3 wait
    /// on you."
    pub fn question(&self, repo: &str, decide: usize) -> String {
        let main = match (self.red, self.on_it) {
            (true, Some(who)) => format!("{repo}'s main is red and {who} is on it"),
            (true, None) => format!("{repo}'s main is red and nobody is on it"),
            (false, _) => format!("{repo}'s main is green"),
        };
        match decide {
            0 => format!("{main}; nothing waits on you."),
            1 => format!("{main}; 1 waits on you."),
            n => format!("{main}; {n} wait on you."),
        }
    }

    /// What it spent today, in dollars: "$2.10 today".
    pub fn spend(&self) -> String {
        format!("${}.{:02} today", self.spend_cents / 100, self.spend_cents % 100)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn h(red: bool, waits_on_you: u32, agents: u32) -> Health {
        Health { red, on_it: None, waits_on_you, agents, spend_cents: 0 }
    }

    #[test]
    fn the_overview_asks_about_main_then_what_waits_on_you() {
        let red = Health { on_it: Some("waaagh-ops"), ..h(true, 0, 0) };
        assert_eq!(red.question("ledger", 3), "ledger's main is red and waaagh-ops is on it; 3 wait on you.");
        assert_eq!(h(true, 0, 0).question("ledger", 1), "ledger's main is red and nobody is on it; 1 waits on you.");
        assert_eq!(h(false, 0, 0).question("site", 0), "site's main is green; nothing waits on you.");
    }

    #[test]
    fn red_mains_come_first_then_what_waits_on_you() {
        let mut v = [h(false, 0, 0), h(false, 0, 2), h(true, 0, 0), h(false, 1, 0)];
        v.sort_by(Health::rank);
        assert_eq!(v, [h(true, 0, 0), h(false, 1, 0), h(false, 0, 2), h(false, 0, 0)]);
        assert!(v[3].quiet() && !v[2].quiet());
    }

    #[test]
    fn the_line_says_who_is_on_a_red_main() {
        let red = Health { red: true, on_it: Some("waaagh-ops"), waits_on_you: 2, agents: 1, spend_cents: 210 };
        assert_eq!(red.line(), "main red · waaagh-ops is on it · 2 changes wait on you · 1 agent working");
        assert_eq!(red.spend(), "$2.10 today");
        assert_eq!(h(true, 0, 0).line(), "main red · nobody is on it");
        assert_eq!(h(false, 0, 0).line(), "green and quiet");
    }
}

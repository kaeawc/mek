//! Who wrote a text, and the one way each is shown (docs/platform.md, issue #72): an agent's text is
//! never presented as a person's, in the app or in the terminal.

use serde::{Deserialize, Serialize};

/// Whoever wrote a message. There is no third kind and no default: a caller says which.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Author {
    Person {
        login: String,
    },
    Agent {
        name: String,
        /// The person (or team) it acts for.
        principal: String,
    },
}

impl Author {
    pub fn person(login: impl Into<String>) -> Author {
        Author::Person { login: login.into() }
    }

    pub fn agent(name: impl Into<String>, principal: impl Into<String>) -> Author {
        Author::Agent { name: name.into(), principal: principal.into() }
    }

    pub fn is_agent(&self) -> bool {
        matches!(self, Author::Agent { .. })
    }

    /// What starts every line of an agent's text, and no person's: `[agent NAME for PRINCIPAL] `.
    pub fn marker(&self) -> String {
        match self {
            Author::Person { login } => format!("{login}: "),
            Author::Agent { name, principal } => format!("[agent {name} for {principal}] "),
        }
    }

    /// The only way text by an author is shown. An agent's marker starts each line, so no line of
    /// it can pass for a person's; a person's text never gets the agent's look because its prefix is
    /// the person's login only on the first line.
    pub fn show(&self, body: &str) -> String {
        let marker = self.marker();
        match self {
            Author::Agent { .. } => body.split('\n').map(|line| format!("{marker}{line}")).collect::<Vec<_>>().join("\n"),
            Author::Person { .. } => format!("{marker}{body}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_text_always_carries_the_agent_and_who_it_acts_for() {
        let agent = Author::agent("fixer", "ada");
        for body in ["", "done", "a\nb\n\nc", "ada: looks fine to me"] {
            let shown = agent.show(body);
            assert!(shown.split('\n').all(|l| l.starts_with("[agent fixer for ada] ")), "{shown:?}");
        }
    }

    #[test]
    fn a_person_is_not_shown_as_an_agent_and_the_other_way_round() {
        let shown = Author::person("ada").show("[agent fixer for ada] hi");
        assert_eq!(shown, "ada: [agent fixer for ada] hi");
        assert!(!Author::person("ada").is_agent() && Author::agent("a", "b").is_agent());
        assert_ne!(Author::person("fixer").show("x"), Author::agent("fixer", "ada").show("x"));
    }

    #[test]
    fn it_round_trips_and_names_its_kind() {
        for author in [Author::person("ada"), Author::agent("fixer", "ada")] {
            let json = serde_json::to_string(&author).expect("json");
            assert_eq!(serde_json::from_str::<Author>(&json).expect("json"), author);
        }
        assert_eq!(serde_json::to_string(&Author::agent("f", "p")).expect("json"), r#"{"kind":"agent","name":"f","principal":"p"}"#);
        assert!(serde_json::from_str::<Author>(r#"{"kind":"agent","name":"f"}"#).is_err(), "an agent needs its principal");
    }
}

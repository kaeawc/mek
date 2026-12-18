//! An issue's line in the Issues list, as the page and `mek issue list` say it: its area, then
//! where it stands in words, and for a ready one who could take it (an agent whose grant lets it
//! claim issues in the repository, or a person).

/// Where an issue stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stands {
    /// Open, unblocked and unclaimed.
    Ready,
    /// Someone has it: an agent with its grant, or a person.
    Claimed(&'static str),
    /// It waits on another issue.
    Blocked(&'static str),
}

/// The first agent that may claim issues in `repo`: its grant names "claim issues" and the
/// repository. `agents` holds each agent's name, what it may do and where.
pub fn taker(repo: &str, agents: &[(&'static str, &[&str], &[&str])]) -> Option<&'static str> {
    agents.iter().find(|(_, may, repos)| may.contains(&"claim issues") && repos.contains(&repo)).map(|a| a.0)
}

/// The line under an issue's title: "billing · waaagh-impl could take it".
pub fn line(area: &str, stands: Stands, taker: Option<&str>) -> String {
    match (stands, taker) {
        (Stands::Ready, Some(agent)) => format!("{area} · {agent} could take it"),
        (Stands::Ready, None) => format!("{area} · ready for a person"),
        (Stands::Claimed(by), _) => format!("{area} · claimed by {by}"),
        (Stands::Blocked(on), _) => format!("{area} · waits on {on}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AGENTS: &[(&str, &[&str], &[&str])] =
        &[("waaagh-fix", &["push"], &["ledger"]), ("waaagh-impl", &["push", "claim issues"], &["ledger"])];

    #[test]
    fn a_ready_issue_names_who_could_take_it() {
        assert_eq!(taker("ledger", AGENTS), Some("waaagh-impl"));
        assert_eq!(taker("site", AGENTS), None);
        assert_eq!(line("billing", Stands::Ready, taker("ledger", AGENTS)), "billing · waaagh-impl could take it");
        assert_eq!(line("docs", Stands::Ready, None), "docs · ready for a person");
        assert_eq!(line("sync", Stands::Claimed("Ana Lima"), None), "sync · claimed by Ana Lima");
        assert_eq!(line("api", Stands::Blocked("#84"), None), "api · waits on #84");
    }
}

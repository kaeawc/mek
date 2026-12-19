//! What a level of the org sets, in words a person reads rather than keys they set: "2 people
//! review", "lint, test-e2e must pass". The org's Overview tags each level of its tree with these,
//! so the hierarchy (org > directory > repository) shows what flows down (PRODUCT.md, "The org
//! shows what each level sets"). `mek repo org` gives the same words in its `sets` field. A
//! directory's Overview splits them into what it sets itself and what it inherits (PRODUCT.md, "A
//! directory says what it sets and what it inherits"); `mek repo dir` gives both, as `sets` and
//! `inherits`.

/// One setting and its value, in words: ("review.required", "2 people") is "2 people review".
/// An unknown key reads as "key: value", so nothing set is ever hidden.
pub fn phrase(key: &str, value: &str) -> String {
    match key {
        "review.required" if value.starts_with("1 ") => format!("{value} reviews"),
        "review.required" => format!("{value} review"),
        "ci.required_checks" => format!("{value} must pass"),
        "billing.limit" => format!("{value} a month"),
        "review.self_approve_wait" if value == "off" => "approve your own at once".to_string(),
        "review.self_approve_wait" => format!("wait {value} to approve your own"),
        "ci.flaky_retry" if value == "never" => "flaky tests never retry".to_string(),
        "ci.flaky_retry" => format!("flaky tests retry {value}"),
        "ci.machine" => format!("checks run on {value}"),
        "changes.stale_after" => format!("stale after {value}"),
        _ => format!("{key}: {value}"),
    }
}

/// The first `most` settings of a level as one tag, "2 people review · lint, test-e2e must pass",
/// with "+N more" for the rest. Nothing set: an empty string.
pub fn sets(rules: &[(&str, &str)], most: usize) -> String {
    let mut parts: Vec<String> = rules.iter().take(most).map(|(k, v)| phrase(k, v)).collect();
    if rules.len() > most {
        parts.push(format!("+{} more", rules.len() - most));
    }
    parts.join(" · ")
}

/// A rule as a level shows it: the words, and where it stands against the level above.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub words: String,
    pub note: String,
}

/// What a level sets itself, then what it inherits. `own` is its rules; `above` is what applies
/// just above it, each with where that was set ("northwind", "payments/"). A rule set here says
/// what it replaces; a rule set only above says where it comes from.
pub fn here_and_above(own: &[(&str, &str)], above: &[(&str, &str, &str)]) -> (Vec<Line>, Vec<Line>) {
    let set = own
        .iter()
        .map(|(k, v)| {
            let note = match above.iter().find(|(ak, _, _)| ak == k) {
                Some((_, av, from)) if av == v => format!("{from} sets the same"),
                Some((_, av, from)) => format!("{from}: {}", phrase(k, av)),
                None => "set only here".to_string(),
            };
            Line { words: phrase(k, v), note }
        })
        .collect();
    let inherited = above
        .iter()
        .filter(|(k, _, _)| !own.iter().any(|(ok, _)| ok == k))
        .map(|(k, v, from)| Line { words: phrase(k, v), note: format!("from {from}") })
        .collect();
    (set, inherited)
}

/// A repository's Settings question: how many settings differ from the org's defaults, and how
/// many of those it sets itself. "3 settings differ from northwind; 1 is set on ledger."
pub fn differ_line(org: &str, repo: &str, differ: usize, here: usize) -> String {
    let settings = if differ == 1 { "1 setting differs".to_string() } else { format!("{differ} settings differ") };
    match (differ, here) {
        (0, _) => format!("{repo} uses {org}'s defaults."),
        (1, 0) => format!("{settings} from {org}, set above {repo}."),
        (_, 0) => format!("{settings} from {org}, all set above {repo}."),
        (_, 1) => format!("{settings} from {org}; 1 is set on {repo}."),
        (_, h) => format!("{settings} from {org}; {h} are set on {repo}."),
    }
}

/// A directory's question: main's health, then the first rule it sets, in one sentence.
/// "ledger's main is red; here 2 people review."
pub fn dir_line(dir: &str, red: Option<&str>, own: &[(&str, &str)]) -> String {
    let health = match red {
        Some(r) => format!("{r}'s main is red"),
        None => format!("{dir}/ is green"),
    };
    match own.first() {
        Some((k, v)) => format!("{health}; here {}.", phrase(k, v)),
        None => format!("{health}; it sets nothing of its own."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_setting_reads_as_words() {
        assert_eq!(phrase("review.required", "1 person"), "1 person reviews");
        assert_eq!(phrase("review.required", "2 people"), "2 people review");
        assert_eq!(phrase("ci.required_checks", "lint, test-e2e"), "lint, test-e2e must pass");
        assert_eq!(phrase("billing.limit", "$25.00"), "$25.00 a month");
        assert_eq!(phrase("review.self_approve_wait", "off"), "approve your own at once");
        assert_eq!(phrase("ci.flaky_retry", "never"), "flaky tests never retry");
        assert_eq!(phrase("ci.machine", "shared-cpu-2x"), "checks run on shared-cpu-2x");
        assert_eq!(phrase("changes.stale_after", "3 days"), "stale after 3 days");
        assert_eq!(phrase("new.key", "x"), "new.key: x");
    }

    #[test]
    fn a_tag_names_the_first_few_and_counts_the_rest() {
        let rules = [("review.required", "1 person"), ("ci.required_checks", "lint"), ("billing.limit", "$25.00")];
        assert_eq!(sets(&rules, 2), "1 person reviews · lint must pass · +1 more");
        assert_eq!(sets(&rules, 3), "1 person reviews · lint must pass · $25.00 a month");
        assert_eq!(sets(&[], 3), "");
    }

    #[test]
    fn a_directory_says_what_it_sets_and_inherits() {
        let own = [("review.required", "2 people"), ("ci.required_checks", "lint, test-e2e")];
        let above = [("review.required", "1 person", "northwind"), ("billing.limit", "$25.00", "northwind")];
        let (set, inherited) = here_and_above(&own, &above);
        assert_eq!(set[0].words, "2 people review");
        assert_eq!(set[0].note, "northwind: 1 person reviews");
        assert_eq!(set[1].note, "set only here");
        assert_eq!(inherited.len(), 1, "a rule set here is not inherited too");
        assert_eq!((inherited[0].words.as_str(), inherited[0].note.as_str()), ("$25.00 a month", "from northwind"));
        let (same, _) = here_and_above(&[("billing.limit", "$25.00")], &above);
        assert_eq!(same[0].note, "northwind sets the same");
        assert_eq!(dir_line("payments", Some("ledger"), &own), "ledger's main is red; here 2 people review.");
        assert_eq!(dir_line("web", None, &[]), "web/ is green; it sets nothing of its own.");
        // From several levels above: each says where from, in the order given.
        let mixed = [("review.required", "2 people", "a/"), ("billing.limit", "$25.00", "northwind")];
        let (set, inherited) = here_and_above(&[], &mixed);
        assert_eq!(set, Vec::new());
        assert_eq!(inherited.iter().map(|l| l.note.as_str()).collect::<Vec<_>>(), ["from a/", "from northwind"]);
        assert_eq!(here_and_above(&[], &[]), (Vec::new(), Vec::new()));
    }

    #[test]
    fn a_repository_says_how_many_settings_differ_and_how_many_it_sets() {
        assert_eq!(differ_line("northwind", "ledger", 3, 1), "3 settings differ from northwind; 1 is set on ledger.");
        assert_eq!(differ_line("northwind", "site", 1, 0), "1 setting differs from northwind, set above site.");
        assert_eq!(differ_line("northwind", "z", 2, 0), "2 settings differ from northwind, all set above z.");
        assert_eq!(differ_line("northwind", "x", 0, 0), "x uses northwind's defaults.");
        assert_eq!(differ_line("northwind", "y", 2, 2), "2 settings differ from northwind; 2 are set on y.");
    }
}

//! What a level of the org sets, in words a person reads rather than keys they set: "2 people
//! review", "lint, test-e2e must pass". The org's Overview tags each level of its tree with these,
//! so the hierarchy (org > directory > repository) shows what flows down (PRODUCT.md, "The org
//! shows what each level sets"). `mek repo org` gives the same words in its `sets` field.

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
}

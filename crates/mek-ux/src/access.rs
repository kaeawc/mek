//! What a member can do, in words, for people and agents alike: People lists both, most able first
//! (PRODUCT.md, "People says who can do what"). A person's role and an agent's grant both read as
//! one of these. `mek access list` gives the same words in its `can` field.

/// What a member can do, most first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Can {
    /// Change rules, settings and members, and merge.
    Rules,
    /// Push and open changes; a change merges once its review passes.
    Push,
    /// An agent that may only alert and ask (for a limit, an answer); it never changes code.
    Ask,
    /// Comment, file findings and read; nothing it does changes code.
    Comment,
}

impl Can {
    /// A person's role: admin and maintain change rules, write pushes, the rest comment.
    pub fn of_role(role: &str) -> Self {
        match role.split(',').next().unwrap_or("").trim() {
            "admin" | "maintain" => Can::Rules,
            "write" => Can::Push,
            _ => Can::Comment,
        }
    }

    /// An agent's grant: one that may push pushes, one that may comment comments, any other only
    /// alerts and asks.
    pub fn of_grant(may: &[&str]) -> Self {
        if may.contains(&"push") {
            Can::Push
        } else if may.contains(&"comment") {
            Can::Comment
        } else {
            Can::Ask
        }
    }

    /// The few words a row shows.
    pub const fn words(self) -> &'static str {
        match self {
            Can::Rules => "can change rules and merge",
            Can::Push => "can push and open changes",
            Can::Ask => "can send alerts and ask",
            Can::Comment => "can comment and read",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_and_grants_read_as_what_they_allow() {
        assert_eq!(Can::of_role("admin"), Can::Rules);
        assert_eq!(Can::of_role("maintain, billing"), Can::Rules);
        assert_eq!(Can::of_role("write"), Can::Push);
        assert_eq!(Can::of_role("read"), Can::Comment);
        assert_eq!(Can::of_grant(&["push", "open changes"]), Can::Push);
        assert_eq!(Can::of_grant(&["comment", "file findings"]), Can::Comment);
        assert_eq!(Can::of_grant(&["send alerts", "ask for a higher limit"]), Can::Ask);
        let mut v = [Can::Comment, Can::Ask, Can::Rules, Can::Push];
        v.sort();
        assert_eq!(v, [Can::Rules, Can::Push, Can::Ask, Can::Comment]);
    }
}

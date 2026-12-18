//! A repository's Security page and `mek alert list`: a leaked secret interrupts; the rest waits
//! grouped by the fix that clears it, each fix saying how many alerts it clears and whether mek
//! shows the vulnerable code reachable from code that ships. Fixes that interrupt come first.

/// Whether a fix's vulnerable code runs in what ships, as mek's call graph shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// Called from this place in the repository's code.
    From(&'static str),
    /// Nothing that ships calls it.
    Never,
    /// Only in development dependencies: in no shipped binary.
    DevOnly,
    /// The advisory names no function, so mek can't tell.
    Unknown,
}

/// One fix and the alerts it clears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fix {
    pub what: &'static str,
    pub clears: u32,
    pub severity: &'static str,
    pub reach: Reach,
}

impl Fix {
    /// mek shows the vulnerable code reachable from code that ships.
    pub fn reachable(&self) -> bool {
        matches!(self.reach, Reach::From(_))
    }

    /// It interrupts (PRODUCT.md, Security): reachable, or the advisory names no function and is
    /// high or critical.
    pub fn interrupts(&self) -> bool {
        self.reachable() || (self.reach == Reach::Unknown && matches!(self.severity, "high" | "critical"))
    }

    /// The line beside it: "clears 3 · reachable from src/ingest.rs:88".
    pub fn line(&self) -> String {
        let clears = format!("clears {}", self.clears);
        let reach = match self.reach {
            Reach::From(place) => format!("reachable from {place}"),
            Reach::Never => "not reachable".to_string(),
            Reach::DevOnly => "dev-only, ships nowhere".to_string(),
            Reach::Unknown => "reach unknown".to_string(),
        };
        format!("{clears} · {reach}")
    }
}

/// The order the page and the CLI list fixes in: those that interrupt first, then the most alerts
/// cleared.
pub fn order(fixes: &mut [Fix]) {
    fixes.sort_by(|a, b| b.interrupts().cmp(&a.interrupts()).then(b.clears.cmp(&a.clears)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reachable_fixes_come_first_then_the_most_cleared() {
        let mut v = [
            Fix { what: "a", clears: 4, severity: "medium", reach: Reach::DevOnly },
            Fix { what: "b", clears: 1, severity: "high", reach: Reach::From("src/ingest.rs:88") },
            Fix { what: "c", clears: 2, severity: "low", reach: Reach::Unknown },
        ];
        order(&mut v);
        assert_eq!(v.map(|f| f.what), ["b", "a", "c"]);
        assert_eq!(v[0].line(), "clears 1 · reachable from src/ingest.rs:88");
        assert_eq!(v[1].line(), "clears 4 · dev-only, ships nowhere");
    }

    #[test]
    fn an_unknown_reach_interrupts_when_high_or_critical() {
        let f = Fix { what: "x", clears: 1, severity: "critical", reach: Reach::Unknown };
        assert!(f.interrupts() && !f.reachable());
        assert!(!Fix { severity: "low", ..f }.interrupts());
        let mut v = [Fix { what: "a", clears: 9, severity: "low", reach: Reach::Never }, f];
        order(&mut v);
        assert_eq!(v[0].what, "x");
    }
}

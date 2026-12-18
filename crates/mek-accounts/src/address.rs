//! An email address, as an account is found by it.
//!
//! mek takes the common form, `local@domain`, and folds it to lowercase: two accounts can't differ only
//! in case, as on GitHub. It refuses what mail servers rarely accept and what would make trouble in a
//! log or a header: quotes, spaces, control characters, a domain with no dot. Whether the address
//! receives mail is for the verification email to show (docs/accounts.md, step 2).
#![deny(clippy::arithmetic_side_effects)]

/// The longest address (RFC 5321's path limit, less the brackets).
pub const MAX_BYTES: usize = 254;
/// The longest local part (RFC 5321).
pub const MAX_LOCAL: usize = 64;

/// A checked address, in lowercase.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Email(String);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("not an email address mek takes: name@example.com, without spaces or quotes")]
pub struct NotAnAddress;

impl Email {
    /// Checks an address as typed, without the spaces around it.
    pub fn parse(text: &str) -> Result<Email, NotAnAddress> {
        let folded = text.trim().to_lowercase();
        let (local, domain) = folded.split_once('@').ok_or(NotAnAddress)?;
        let label_ok = |l: &str| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-');
        let ok = folded.len() <= MAX_BYTES
            && (1..=MAX_LOCAL).contains(&local.len())
            && local.chars().all(|c| c.is_alphanumeric() || "!#$%&'*+-/=?^_`{|}~.".contains(c))
            && !local.starts_with('.')
            && !local.ends_with('.')
            && !local.contains("..")
            && domain.contains('.')
            && domain.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '.')
            && domain.split('.').all(label_ok);
        if ok { Ok(Email(folded)) } else { Err(NotAnAddress) }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The part before `@`.
    pub fn local(&self) -> &str {
        self.0.split_once('@').map_or(self.0.as_str(), |(local, _)| local)
    }

    /// The address with its local part hidden but its first letter, for a log line: `a…@example.com`.
    pub fn masked(&self) -> String {
        let (local, domain) = self.0.split_once('@').unwrap_or((&self.0, ""));
        let first: String = local.chars().take(1).collect();
        format!("{first}…@{domain}")
    }
}

impl std::fmt::Display for Email {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_addresses_fold_to_lowercase() {
        for (typed, kept) in [
            ("ada@example.com", "ada@example.com"),
            ("  Ada.Lovelace+mek@Example.CO.uk ", "ada.lovelace+mek@example.co.uk"),
            ("o'brien@sub-domain.example.org", "o'brien@sub-domain.example.org"),
            ("jürgen@münchen.de", "jürgen@münchen.de"),
        ] {
            assert_eq!(Email::parse(typed).map(|e| e.as_str().to_owned()), Ok(kept.to_owned()), "{typed}");
        }
    }

    #[test]
    fn what_mek_refuses() {
        let long_local = format!("{}@example.com", "a".repeat(MAX_LOCAL.saturating_add(1)));
        let long = format!("a@{}.com", "b.".repeat(130));
        for bad in [
            "",
            "ada",
            "@example.com",
            "ada@",
            "ada@localhost",
            "ada@@example.com",
            "a@b@example.com",
            "ada lovelace@example.com",
            "\"ada\"@example.com",
            "ada@exa mple.com",
            "ada@-example.com",
            "ada@example..com",
            ".ada@example.com",
            "ada.@example.com",
            "a..da@example.com",
            "ada\n@example.com",
            "ada@example.com\r\nBcc: x@y.z",
            &long_local,
            &long,
        ] {
            assert_eq!(Email::parse(bad), Err(NotAnAddress), "{bad:?}");
        }
    }

    #[test]
    fn its_parts() {
        let e = Email::parse("Ada.L@Example.com").expect("an address");
        assert_eq!((e.local(), e.masked().as_str(), e.to_string().as_str()), ("ada.l", "a…@example.com", "ada.l@example.com"));
    }
}

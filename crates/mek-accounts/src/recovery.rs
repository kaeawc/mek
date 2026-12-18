//! Recovery codes: ten single-use codes shown once when two-factor is turned on, for when the phone is
//! lost. GitHub's shape: `xxxxx-xxxxx`, ten lowercase hex digits. Each is 40 random bits, so a SHA-256
//! of it is enough to keep (no password hash: nothing is guessable about it), and sign-in's rate limits
//! keep guessing to a few tries a minute.
#![deny(clippy::arithmetic_side_effects)]

use crate::token::{Digest, hex};
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};

/// Codes made at once.
pub const COUNT: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the system's random generator failed")]
pub struct RandomFailed;

/// New codes, to show the person once, and the digests to keep.
pub fn generate() -> Result<(Vec<String>, Vec<Digest>), RandomFailed> {
    let rng = SystemRandom::new();
    let mut codes = Vec::with_capacity(COUNT);
    for _ in 0..COUNT {
        let mut bytes = [0u8; 5];
        rng.fill(&mut bytes).map_err(|_| RandomFailed)?;
        let h = hex(&bytes);
        let (a, b) = h.split_at(5);
        codes.push(format!("{a}-{b}"));
    }
    let digests = codes.iter().filter_map(|c| of(c)).collect();
    Ok((codes, digests))
}

/// The digest of a code as typed, if it has a code's shape: ten hex digits, with or without the dash
/// and spaces, in either case.
pub fn of(typed: &str) -> Option<Digest> {
    let plain: String = typed.chars().filter(|c| *c != '-' && !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    (plain.len() == 10 && plain.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| Digest::stored(hex(digest(&SHA256, plain.as_bytes()).as_ref())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ten_new_codes_and_their_digests() {
        let (codes, digests) = generate().expect("codes");
        assert_eq!((codes.len(), digests.len()), (COUNT, COUNT));
        for (c, d) in codes.iter().zip(&digests) {
            assert_eq!((c.len(), c.as_bytes()[5]), (11, b'-'), "{c}");
            assert_eq!(of(c).as_ref(), Some(d));
            assert_eq!(of(&c.to_uppercase().replace('-', " ")).as_ref(), Some(d), "typed another way");
        }
        let mut unique = codes.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), COUNT);
    }

    #[test]
    fn what_isnt_a_code() {
        for bad in ["", "12345", "12345-1234", "12345-123456", "g2345-12345"] {
            assert_eq!(of(bad), None, "{bad}");
        }
    }
}

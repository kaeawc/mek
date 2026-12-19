//! A session's secret. The browser holds the token; mek keeps only its SHA-256 [`Digest`], so a copy
//! of the database signs no one in. 32 bytes from the system's generator, as base64url: 43 characters.
#![deny(clippy::arithmetic_side_effects)]

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};

const BYTES: usize = 32;
/// Its length as text.
pub const CHARS: usize = 43;

/// A secret a person holds. Never logged: `Debug` shows nothing of it.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(..)")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the system's random generator failed")]
pub struct RandomFailed;

impl Token {
    /// A new one.
    pub fn new() -> Result<Token, RandomFailed> {
        let mut bytes = [0u8; BYTES];
        SystemRandom::new().fill(&mut bytes).map_err(|_| RandomFailed)?;
        Ok(Token(URL_SAFE_NO_PAD.encode(bytes)))
    }

    /// One as presented, if it has a token's shape. Anything else can't be one, and is never looked up.
    pub fn presented(text: &str) -> Option<Token> {
        let ok = text.len() == CHARS && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        ok.then(|| Token(text.to_owned()))
    }

    /// The text to hand the person, once.
    pub fn reveal(&self) -> &str {
        &self.0
    }

    /// What a store keeps.
    pub fn digest(&self) -> Digest {
        Digest(hex(digest(&SHA256, self.0.as_bytes()).as_ref()))
    }

    /// What a store keeps for a command line's session: another digest than a browser's, so no version
    /// that doesn't know command lines (one a deploy rolled back to) finds it by a cookie.
    pub fn cli_digest(&self) -> Digest {
        Digest(hex(digest(&SHA256, format!("cli:{}", self.0).as_bytes()).as_ref()))
    }

    /// [`Token::digest`], or [`Token::cli_digest`] for a command line's session.
    pub fn session_digest(&self, cli: bool) -> Digest {
        if cli { self.cli_digest() } else { self.digest() }
    }
}

/// A token's SHA-256, in hex: what a store keeps and finds a session by.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Digest(String);

impl Digest {
    /// One read back from a store.
    pub fn stored(hex: String) -> Digest {
        Digest(hex)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::with_capacity(bytes.len().saturating_mul(2)), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// A new random id, 16 bytes in hex.
pub fn id() -> Result<String, RandomFailed> {
    let mut bytes = [0u8; 16];
    SystemRandom::new().fill(&mut bytes).map_err(|_| RandomFailed)?;
    Ok(hex(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_has_its_shape_and_is_new_each_time() {
        let a = Token::new().expect("token");
        assert_eq!(a.reveal().len(), CHARS);
        assert_eq!(Token::presented(a.reveal()), Some(a.clone()));
        assert_ne!(Token::new().expect("token"), a);
        assert_eq!(format!("{a:?}"), "Token(..)");
        assert_eq!(a.digest().as_str().len(), 64);
        assert_eq!(a.digest(), a.clone().digest());
    }

    #[test]
    fn only_a_tokens_shape_is_presented() {
        for bad in
            ["", "short", &"a".repeat(CHARS.saturating_add(1)), &format!("{}=", "a".repeat(CHARS.saturating_sub(1))), &"é".repeat(21)]
        {
            assert_eq!(Token::presented(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_digest_is_sha256() {
        // SHA-256("abc"), FIPS 180-2.
        assert_eq!(Token("abc".into()).digest().as_str(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(id().expect("id").len(), 32);
    }
}

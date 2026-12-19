//! Codes from an authenticator app (RFC 6238, TOTP): HMAC-SHA-1, 30-second steps, 6 digits, as every
//! authenticator app reads from an `otpauth://` URI. A code is accepted one step early or late, for a
//! phone's clock, and never twice: [`Totp::check`] answers the step it matched, which the account keeps,
//! and refuses that step and any before it.
#![deny(clippy::arithmetic_side_effects)]

use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};

/// Seconds a code lasts.
pub const STEP: u64 = 30;
/// Digits of a code.
pub const DIGITS: usize = 6;
/// Bytes of a secret: 160 bits, as RFC 4226 recommends for SHA-1.
pub const SECRET_BYTES: usize = 20;

/// A shared secret. Never logged: `Debug` shows nothing of it.
#[derive(Clone, PartialEq, Eq)]
pub struct Totp {
    secret: Vec<u8>,
}

impl std::fmt::Debug for Totp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Totp(..)")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the system's random generator failed")]
pub struct RandomFailed;

impl Totp {
    /// A new secret.
    pub fn new() -> Result<Totp, RandomFailed> {
        let mut secret = vec![0u8; SECRET_BYTES];
        SystemRandom::new().fill(&mut secret).map_err(|_| RandomFailed)?;
        Ok(Totp { secret })
    }

    /// One kept before.
    pub fn from_bytes(secret: Vec<u8>) -> Totp {
        Totp { secret }
    }

    /// A secret as an app shows it typed: base32, in either case, spaces and padding ignored.
    pub fn from_base32(text: &str) -> Option<Totp> {
        let (mut buffer, mut bits, mut secret) = (0u32, 0u32, Vec::new());
        for c in text.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
            let v = match c.to_ascii_uppercase() {
                c @ b'A'..=b'Z' => c.checked_sub(b'A')?,
                c @ b'2'..=b'7' => c.checked_sub(b'2')?.checked_add(26)?,
                _ => return None,
            };
            buffer = ((buffer << 5) | u32::from(v)) & 0xffff;
            bits = bits.checked_add(5)?;
            if bits >= 8 {
                bits = bits.checked_sub(8)?;
                secret.push(u8::try_from((buffer >> bits) & 0xff).ok()?);
            }
        }
        (!secret.is_empty()).then_some(Totp { secret })
    }

    /// The secret, to keep (sealed: [`crate::seal`]).
    pub fn bytes(&self) -> &[u8] {
        &self.secret
    }

    /// The secret as an app takes it typed: base32, no padding.
    pub fn base32(&self) -> String {
        base32(&self.secret)
    }

    /// The URI an app reads from a QR code: `otpauth://totp/mek:<address>?secret=...&issuer=mek`.
    pub fn uri(&self, account: &str) -> String {
        let label: String = account
            .bytes()
            .map(|b| if b.is_ascii_alphanumeric() || b"@.-_+".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") })
            .collect();
        format!("otpauth://totp/mek:{label}?secret={}&issuer=mek&algorithm=SHA1&digits={DIGITS}&period={STEP}", self.base32())
    }

    /// The code for a step.
    pub fn code(&self, step: u64) -> String {
        let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &self.secret);
        let tag = hmac::sign(&key, &step.to_be_bytes());
        let mac = tag.as_ref();
        let at = usize::from(mac.last().copied().unwrap_or(0) & 0x0f);
        let word = mac.get(at..at.saturating_add(4)).and_then(|w| <[u8; 4]>::try_from(w).ok()).map_or(0, u32::from_be_bytes);
        format!("{:06}", (word & 0x7fff_ffff) % 1_000_000)
    }

    /// The step a code matches at `unix_secs`, one step either side, if it is later than `last`, the
    /// step a code was last accepted at. The comparison doesn't stop at the first difference.
    pub fn check(&self, code: &str, unix_secs: u64, last: Option<u64>) -> Option<u64> {
        let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        if code.len() != DIGITS || !code.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let now = unix_secs / STEP;
        let mut found = None;
        for step in [now.checked_sub(1), Some(now), now.checked_add(1)].into_iter().flatten() {
            let same = self.code(step).bytes().zip(code.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0;
            if same && last.is_none_or(|l| step > l) && found.is_none() {
                found = Some(step);
            }
        }
        found
    }
}

/// RFC 4648 base32, uppercase, no padding.
fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = String::new();
    let (mut buffer, mut bits) = (0u32, 0u32);
    for &b in bytes {
        buffer = (buffer << 8) | u32::from(b);
        bits = bits.saturating_add(8);
        while bits >= 5 {
            bits = bits.saturating_sub(5);
            out.push(char::from(ALPHABET[usize::try_from((buffer >> bits) & 31).unwrap_or(0)]));
        }
        buffer &= (1u32 << bits).wrapping_sub(1);
    }
    if bits > 0 {
        out.push(char::from(ALPHABET[usize::try_from((buffer << 5u32.saturating_sub(bits)) & 31).unwrap_or(0)]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rfc() -> Totp {
        Totp::from_bytes(b"12345678901234567890".to_vec())
    }

    /// RFC 6238, appendix B, SHA-1: the 8-digit codes' last six digits.
    #[test]
    fn the_rfcs_vectors() {
        for (t, code) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(rfc().code(t / STEP), code, "T = {t}");
        }
    }

    #[test]
    fn one_step_either_side_and_never_twice() {
        let t = rfc();
        let at = 1_111_111_111;
        let step = at / STEP;
        assert_eq!(t.check("050471", at, None), Some(step));
        assert_eq!(t.check(" 050 471 ", at, None), Some(step), "spaces as an app shows them");
        assert_eq!(t.check("050471", at, Some(step)), None, "the same code again");
        assert_eq!(t.check(&t.code(step - 1), at, None), Some(step - 1));
        assert_eq!(t.check(&t.code(step + 1), at, None), Some(step + 1));
        assert_eq!(t.check(&t.code(step - 2), at, None), None);
        assert_eq!(t.check(&t.code(step + 2), at, None), None);
        assert_eq!(t.check(&t.code(step - 1), at, Some(step)), None, "an earlier step after a later one");
        for bad in ["", "05047", "0504711", "abcdef", "０５０４７１"] {
            assert_eq!(t.check(bad, at, None), None, "{bad}");
        }
    }

    #[test]
    fn base32_and_the_uri() {
        // RFC 4648, section 10.
        for (input, out) in
            [("", ""), ("f", "MY"), ("fo", "MZXQ"), ("foo", "MZXW6"), ("foob", "MZXW6YQ"), ("fooba", "MZXW6YTB"), ("foobar", "MZXW6YTBOI")]
        {
            assert_eq!(base32(input.as_bytes()), out, "{input}");
        }
        assert_eq!(rfc().base32(), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(
            rfc().uri("ada lovelace@example.com"),
            "otpauth://totp/mek:ada%20lovelace@example.com?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=mek&algorithm=SHA1&digits=6&period=30"
        );
        assert_eq!(Totp::from_base32("gezd gnbv gy3t qojq gezd gnbv gy3t qojq"), Some(rfc()));
        assert_eq!(Totp::from_base32("GEZ1"), None);
        let new = Totp::new().expect("secret");
        assert_eq!(Totp::from_base32(&new.base32()), Some(new.clone()));
        assert_eq!((new.bytes().len(), format!("{new:?}")), (SECRET_BYTES, "Totp(..)".to_owned()));
    }
}

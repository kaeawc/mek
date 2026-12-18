//! Secrets mek must read back, sealed at rest: an authenticator app's secret can't be kept as a hash,
//! since every code is checked against it. AES-256-GCM with a key only the server holds
//! (`MEK_ACCOUNTS_KEY`, 32 bytes in base64), a random 96-bit nonce per seal, and the account's id as
//! associated data, so a sealed secret copied onto another account doesn't open.
#![deny(clippy::arithmetic_side_effects)]

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};

/// The server's key. Never logged: `Debug` shows nothing of it.
pub struct SealKey(LessSafeKey);

impl std::fmt::Debug for SealKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SealKey(..)")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SealError {
    #[error("the key is not 32 bytes in base64")]
    BadKey,
    #[error("the system's random generator failed")]
    Random,
    /// Altered, made with another key, or for another account.
    #[error("a sealed secret doesn't open")]
    Unopenable,
}

impl SealKey {
    /// Reads a key: 32 bytes, in standard base64.
    pub fn from_base64(text: &str) -> Result<SealKey, SealError> {
        let bytes = STANDARD.decode(text.trim()).map_err(|_| SealError::BadKey)?;
        Self::from_bytes(&bytes)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<SealKey, SealError> {
        if bytes.len() != 32 {
            return Err(SealError::BadKey);
        }
        Ok(SealKey(LessSafeKey::new(UnboundKey::new(&AES_256_GCM, bytes).map_err(|_| SealError::BadKey)?)))
    }

    /// A new random key, in base64, for `MEK_ACCOUNTS_KEY`.
    pub fn generate() -> Result<String, SealError> {
        let mut bytes = [0u8; 32];
        SystemRandom::new().fill(&mut bytes).map_err(|_| SealError::Random)?;
        Ok(STANDARD.encode(bytes))
    }

    /// The nonce, then the ciphertext and its tag.
    pub fn seal(&self, plain: &[u8], account: &str) -> Result<Vec<u8>, SealError> {
        let mut nonce = [0u8; NONCE_LEN];
        SystemRandom::new().fill(&mut nonce).map_err(|_| SealError::Random)?;
        let mut body = plain.to_vec();
        self.0
            .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(account.as_bytes()), &mut body)
            .map_err(|_| SealError::Unopenable)?;
        let mut out = nonce.to_vec();
        out.extend_from_slice(&body);
        Ok(out)
    }

    pub fn open(&self, sealed: &[u8], account: &str) -> Result<Vec<u8>, SealError> {
        let (nonce, body) = sealed.split_at_checked(NONCE_LEN).ok_or(SealError::Unopenable)?;
        let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| SealError::Unopenable)?;
        let mut body = body.to_vec();
        let plain = self.0.open_in_place(nonce, Aad::from(account.as_bytes()), &mut body).map_err(|_| SealError::Unopenable)?;
        Ok(plain.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> SealKey {
        SealKey::from_base64(&SealKey::generate().expect("key")).expect("a key")
    }

    #[test]
    fn a_seal_opens_for_its_account_and_key_only() {
        let k = key();
        let sealed = k.seal(b"secret", "acct-1").expect("seal");
        assert_eq!(k.open(&sealed, "acct-1").expect("open"), b"secret");
        assert_ne!(k.seal(b"secret", "acct-1").expect("seal"), sealed, "a new nonce each time");
        assert_eq!(k.open(&sealed, "acct-2"), Err(SealError::Unopenable), "another account");
        assert_eq!(key().open(&sealed, "acct-1"), Err(SealError::Unopenable), "another key");
        let mut altered = sealed.clone();
        if let Some(b) = altered.last_mut() {
            *b ^= 1;
        }
        assert_eq!(k.open(&altered, "acct-1"), Err(SealError::Unopenable));
        assert_eq!(k.open(&sealed[..5], "acct-1"), Err(SealError::Unopenable));
    }

    #[test]
    fn only_a_32_byte_key_reads() {
        assert_eq!(SealKey::from_base64("c2hvcnQ=").err(), Some(SealError::BadKey));
        assert_eq!(SealKey::from_base64("not base64!").err(), Some(SealError::BadKey));
        assert_eq!(format!("{:?}", key()), "SealKey(..)");
    }
}

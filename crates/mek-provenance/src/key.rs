//! Ed25519 keys (ring), with a context string in front of every signed message so a signature made for
//! one purpose (an edit record) never verifies as another (a checkpoint, a cosignature, a proof).

use crate::{hex, parse_hex};
use ring::rand::SystemRandom;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// What a signature is for. Each is a distinct prefix of the signed bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    /// A hook's edit record, signed with the user's key.
    Edit,
    /// A log checkpoint, signed with the log's key.
    Checkpoint,
    /// A witness's cosignature of a checkpoint.
    Cosign,
    /// A notary's statement that a provider sent a tool call ([`crate::proof::Notarized`]).
    Notary,
}

impl Context {
    fn prefix(self) -> &'static [u8] {
        match self {
            Context::Edit => b"mek-provenance/edit/v1\n",
            Context::Checkpoint => b"mek-provenance/checkpoint/v1\n",
            Context::Cosign => b"mek-provenance/cosign/v1\n",
            Context::Notary => b"mek-provenance/notary/v1\n",
        }
    }

    fn message(self, msg: &[u8]) -> Vec<u8> {
        let prefix = self.prefix();
        let mut out = Vec::with_capacity(prefix.len().saturating_add(msg.len()));
        out.extend_from_slice(prefix);
        out.extend_from_slice(msg);
        out
    }
}

/// Why a key couldn't be made or read.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum KeyError {
    #[error("the system random source failed")]
    Random,
    #[error("not an Ed25519 PKCS#8 key")]
    Malformed,
}

/// A private signing key. Its bytes never appear in `Debug`.
pub struct SigningKey(Ed25519KeyPair);

impl SigningKey {
    /// A new key, and its PKCS#8 bytes to keep (in a file with the user's permissions only).
    pub fn generate() -> Result<(SigningKey, Vec<u8>), KeyError> {
        let doc = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).map_err(|_| KeyError::Random)?;
        let bytes = doc.as_ref().to_vec();
        Ok((SigningKey::from_pkcs8(&bytes)?, bytes))
    }

    /// Reads a key from PKCS#8 bytes, as [`SigningKey::generate`] gives them.
    pub fn from_pkcs8(bytes: &[u8]) -> Result<SigningKey, KeyError> {
        Ed25519KeyPair::from_pkcs8_maybe_unchecked(bytes).map(SigningKey).map_err(|_| KeyError::Malformed)
    }

    pub fn public(&self) -> PublicKey {
        let mut out = [0u8; 32];
        out.copy_from_slice(self.0.public_key().as_ref());
        PublicKey(out)
    }

    /// Signs `msg` for `context`.
    pub fn sign(&self, context: Context, msg: &[u8]) -> Signature {
        let sig = self.0.sign(&context.message(msg));
        let mut out = [0u8; 64];
        out.copy_from_slice(sig.as_ref());
        Signature(out)
    }
}

impl fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SigningKey({})", self.public())
    }
}

/// An Ed25519 public key; on the wire, 64 lowercase hex digits.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PublicKey(pub [u8; 32]);

impl PublicKey {
    /// Whether `sig` is this key's signature of `msg` for `context`.
    pub fn verify(&self, context: Context, msg: &[u8], sig: &Signature) -> bool {
        UnparsedPublicKey::new(&ED25519, &self.0).verify(&context.message(msg), &sig.0).is_ok()
    }

    pub fn parse(text: &str) -> Option<PublicKey> {
        parse_hex::<32>(text).map(PublicKey)
    }
}

impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex(&self.0))
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKey({self})")
    }
}

/// An Ed25519 signature; on the wire, 128 lowercase hex digits.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Signature(pub [u8; 64]);

impl Signature {
    pub fn parse(text: &str) -> Option<Signature> {
        parse_hex::<64>(text).map(Signature)
    }
}

impl fmt::Display for Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex(&self.0))
    }
}

impl fmt::Debug for Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Signature({self})")
    }
}

macro_rules! hex_serde {
    ($ty:ty, $what:literal) => {
        impl Serialize for $ty {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(&self.to_string())
            }
        }
        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let text = String::deserialize(d)?;
                <$ty>::parse(&text).ok_or_else(|| serde::de::Error::custom(concat!("not ", $what)))
            }
        }
    };
}

hex_serde!(PublicKey, "an Ed25519 public key in lowercase hex");
hex_serde!(Signature, "an Ed25519 signature in lowercase hex");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signature_verifies_only_for_its_key_message_and_context() {
        let (key, pkcs8) = SigningKey::generate().expect("key");
        let other = SigningKey::generate().expect("key").0;
        let sig = key.sign(Context::Edit, b"record");
        assert!(key.public().verify(Context::Edit, b"record", &sig));
        assert!(!key.public().verify(Context::Edit, b"another", &sig));
        assert!(!key.public().verify(Context::Checkpoint, b"record", &sig));
        assert!(!other.public().verify(Context::Edit, b"record", &sig));
        assert_eq!(SigningKey::from_pkcs8(&pkcs8).expect("reads back").public(), key.public());
        assert_eq!(SigningKey::from_pkcs8(b"nope").err(), Some(KeyError::Malformed));
    }

    #[test]
    fn keys_and_signatures_round_trip_as_hex() {
        let (key, _) = SigningKey::generate().expect("key");
        let sig = key.sign(Context::Cosign, b"x");
        let json = serde_json::to_string(&(key.public(), sig)).expect("serializes");
        let back: (PublicKey, Signature) = serde_json::from_str(&json).expect("parses");
        assert_eq!(back, (key.public(), sig));
        assert!(serde_json::from_str::<PublicKey>("\"00\"").is_err());
        assert_eq!(format!("{key:?}"), format!("SigningKey({})", key.public()), "Debug shows the public key only");
    }
}

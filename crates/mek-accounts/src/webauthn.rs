//! WebAuthn (Level 2) on `ring`: the checks a relying party makes of a new passkey and of a sign-in
//! with one. `webauthn-rs` needs OpenSSL, which mek doesn't build with (docs/accounts.md, step 4).
//!
//! - **Keys**: ES256 (ECDSA P-256 with SHA-256, signatures in ASN.1 DER) and `EdDSA` (Ed25519): COSE
//!   algorithms -7 and -8. Every authenticator in use offers one of them.
//! - **Attestation** is not asked for (`attestation: "none"`), and a statement that comes anyway is not
//!   checked: mek trusts a passkey because its person added it in sudo mode, not because of who made it.
//! - **Every check** of the spec's §7.1 and §7.2 that applies without attestation: the ceremony's type,
//!   the challenge, the origin, not cross-origin, the RP ID's hash, user presence, user verification when
//!   asked, the algorithm, and for a sign-in the signature over the authenticator data and the client
//!   data's hash, and a signature counter that went forward.
//!
//! Everything here reads a stranger's bytes: nothing panics or reads past its input.
#![deny(clippy::arithmetic_side_effects)]

use crate::cbor::{self, Value};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::digest::{SHA256, digest};
use ring::signature::{ECDSA_P256_SHA256_ASN1, ED25519, UnparsedPublicKey};

/// COSE algorithm ids mek accepts, in the order it prefers them.
pub const ALGORITHMS: [i64; 2] = [-8, -7];

/// The longest credential id the spec allows.
const MAX_ID: usize = 1023;

/// A passkey's public key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublicKey {
    /// An uncompressed P-256 point: `04 || x || y`, 65 bytes.
    Es256(Vec<u8>),
    /// 32 bytes.
    Ed25519(Vec<u8>),
}

impl PublicKey {
    /// As a store keeps it: `es256:` or `ed25519:`, then the key in base64.
    pub fn stored(&self) -> String {
        match self {
            PublicKey::Es256(k) => format!("es256:{}", STANDARD.encode(k)),
            PublicKey::Ed25519(k) => format!("ed25519:{}", STANDARD.encode(k)),
        }
    }

    /// Read back from a store.
    pub fn from_stored(text: &str) -> Option<PublicKey> {
        let (alg, key) = text.split_once(':')?;
        let key = STANDARD.decode(key).ok()?;
        match (alg, key.len()) {
            ("es256", 65) if key.first() == Some(&4) => Some(PublicKey::Es256(key)),
            ("ed25519", 32) => Some(PublicKey::Ed25519(key)),
            _ => None,
        }
    }

    fn verify(&self, message: &[u8], signature: &[u8]) -> bool {
        match self {
            PublicKey::Es256(k) => UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, k).verify(message, signature).is_ok(),
            PublicKey::Ed25519(k) => UnparsedPublicKey::new(&ED25519, k).verify(message, signature).is_ok(),
        }
    }

    /// From a COSE key (RFC 9053): EC2 P-256 with ES256, or OKP Ed25519 with `EdDSA`.
    fn from_cose(key: &Value) -> Result<PublicKey, Refusal> {
        let int = |k| key.int_key(k).and_then(Value::as_int);
        let bytes = |k| key.int_key(k).and_then(Value::as_bytes);
        match (int(1), int(3), int(-1)) {
            // kty EC2, alg ES256, crv P-256.
            (Some(2), Some(-7), Some(1)) => match (bytes(-2), bytes(-3)) {
                (Some(x), Some(y)) if x.len() == 32 && y.len() == 32 => {
                    let mut point = Vec::with_capacity(65);
                    point.push(4);
                    point.extend_from_slice(x);
                    point.extend_from_slice(y);
                    Ok(PublicKey::Es256(point))
                }
                _ => Err(Refusal::Key),
            },
            // kty OKP, alg EdDSA, crv Ed25519.
            (Some(1), Some(-8), Some(6)) => match bytes(-2) {
                Some(x) if x.len() == 32 => Ok(PublicKey::Ed25519(x.to_vec())),
                _ => Err(Refusal::Key),
            },
            _ => Err(Refusal::Algorithm),
        }
    }
}

/// Why a ceremony was refused. The person sees only that the passkey didn't work; the reason is logged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("not base64url")]
    Encoding,
    #[error("the client data isn't what a browser sends")]
    ClientData,
    #[error("the ceremony's type is wrong")]
    Type,
    #[error("the challenge is not the one asked")]
    Challenge,
    #[error("the origin is not mek's")]
    Origin,
    #[error("the authenticator data is malformed")]
    AuthData,
    #[error("the RP ID's hash is not mek's")]
    RpId,
    #[error("the user wasn't present")]
    Presence,
    #[error("the user wasn't verified")]
    Verification,
    #[error("the attestation object is malformed")]
    Attestation,
    #[error("the key is malformed")]
    Key,
    #[error("the key's algorithm isn't ES256 or Ed25519")]
    Algorithm,
    #[error("the credential id doesn't match")]
    Id,
    #[error("the signature doesn't verify")]
    Signature,
    #[error("the signature counter went back: a cloned authenticator")]
    Counter,
}

/// Who mek is to authenticators.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelyingParty {
    /// The host, which passkeys are bound to (`mek.example`).
    pub id: String,
    /// The origin pages are served from (`https://mek.example`).
    pub origin: String,
}

impl RelyingParty {
    /// From mek's public address: `https://host[:port]`, without a path.
    pub fn from_url(url: &str) -> Option<RelyingParty> {
        let origin = url.trim().trim_end_matches('/');
        let rest = origin.strip_prefix("https://")?;
        let host = rest.split(':').next()?;
        let ok = !host.is_empty()
            && !rest.contains(['/', '?', '#', '@'])
            && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
        ok.then(|| RelyingParty { id: host.to_ascii_lowercase(), origin: origin.to_ascii_lowercase() })
    }
}

/// What the browser said it did, from `clientDataJSON`.
#[derive(serde::Deserialize)]
struct ClientData {
    #[serde(rename = "type")]
    kind: String,
    challenge: String,
    origin: String,
    #[serde(rename = "crossOrigin", default)]
    cross_origin: bool,
}

/// Checks the client data, and answers its SHA-256.
fn client_data(raw: &[u8], kind: &str, challenge: &str, rp: &RelyingParty) -> Result<Vec<u8>, Refusal> {
    let data: ClientData = serde_json::from_slice(raw).map_err(|_| Refusal::ClientData)?;
    if data.kind != kind {
        return Err(Refusal::Type);
    }
    if data.challenge != challenge {
        return Err(Refusal::Challenge);
    }
    if data.origin != rp.origin || data.cross_origin {
        return Err(Refusal::Origin);
    }
    Ok(digest(&SHA256, raw).as_ref().to_vec())
}

/// The challenge a ceremony's client data names, so its record can be found before the rest is checked.
pub fn challenge_of(client_data_json: &str) -> Option<String> {
    let raw = URL_SAFE_NO_PAD.decode(client_data_json).ok()?;
    serde_json::from_slice::<ClientData>(&raw).ok().map(|c| c.challenge)
}

const UP: u8 = 0x01;
const UV: u8 = 0x04;
const AT: u8 = 0x40;

/// The fixed part of authenticator data, and the attested credential if there is one.
struct AuthData {
    rp_id_hash: [u8; 32],
    flags: u8,
    counter: u32,
    credential: Option<(Vec<u8>, PublicKey)>,
}

fn auth_data(bytes: &[u8]) -> Result<AuthData, Refusal> {
    let head = bytes.get(..37).ok_or(Refusal::AuthData)?;
    let mut rp_id_hash = [0u8; 32];
    rp_id_hash.copy_from_slice(head.get(..32).ok_or(Refusal::AuthData)?);
    let flags = *head.get(32).ok_or(Refusal::AuthData)?;
    let counter = u32::from_be_bytes(head.get(33..37).and_then(|c| c.try_into().ok()).ok_or(Refusal::AuthData)?);
    let rest = bytes.get(37..).ok_or(Refusal::AuthData)?;
    let credential = if flags & AT == 0 {
        None
    } else {
        // aaguid (16), the id's length (2), the id, then the COSE key; extensions may follow.
        let len = usize::from(u16::from_be_bytes(rest.get(16..18).and_then(|l| l.try_into().ok()).ok_or(Refusal::AuthData)?));
        if len > MAX_ID {
            return Err(Refusal::AuthData);
        }
        let end = 18usize.checked_add(len).ok_or(Refusal::AuthData)?;
        let id = rest.get(18..end).ok_or(Refusal::AuthData)?.to_vec();
        let (key, _extensions) = cbor::decode_prefix(rest.get(end..).ok_or(Refusal::AuthData)?).map_err(|_| Refusal::Key)?;
        Some((id, PublicKey::from_cose(&key)?))
    };
    Ok(AuthData { rp_id_hash, flags, counter, credential })
}

fn check_flags(data: &AuthData, rp: &RelyingParty, verified: bool) -> Result<(), Refusal> {
    if data.rp_id_hash.as_slice() != digest(&SHA256, rp.id.as_bytes()).as_ref() {
        return Err(Refusal::RpId);
    }
    if data.flags & UP == 0 {
        return Err(Refusal::Presence);
    }
    if verified && data.flags & UV == 0 {
        return Err(Refusal::Verification);
    }
    Ok(())
}

fn b64(text: &str) -> Result<Vec<u8>, Refusal> {
    URL_SAFE_NO_PAD.decode(text.trim_end_matches('=')).map_err(|_| Refusal::Encoding)
}

/// A new passkey, as `navigator.credentials.create()` answered, in the shape of its `toJSON()`: every
/// part in base64url. Other members (`rawId`, `type`, `transports`, ...) are not read.
#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Registration {
    pub id: String,
    pub response: Attestation,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Attestation {
    #[serde(rename = "clientDataJSON")]
    pub client_data_json: String,
    #[serde(rename = "attestationObject")]
    pub attestation_object: String,
}

/// What a checked registration gives: the credential's id in base64url, its key and counter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewPasskey {
    pub id: String,
    pub key: PublicKey,
    pub counter: u32,
}

/// Checks a registration against the challenge mek asked it for.
pub fn register(r: &Registration, challenge: &str, rp: &RelyingParty, verified: bool) -> Result<NewPasskey, Refusal> {
    client_data(&b64(&r.response.client_data_json)?, "webauthn.create", challenge, rp)?;
    let object = cbor::decode(&b64(&r.response.attestation_object)?).map_err(|_| Refusal::Attestation)?;
    let raw = object.text_key("authData").and_then(Value::as_bytes).ok_or(Refusal::Attestation)?;
    object.text_key("fmt").and_then(Value::as_text).ok_or(Refusal::Attestation)?;
    let data = auth_data(raw)?;
    check_flags(&data, rp, verified)?;
    let Some((id, key)) = data.credential else { return Err(Refusal::AuthData) };
    if b64(&r.id)? != id {
        return Err(Refusal::Id);
    }
    Ok(NewPasskey { id: URL_SAFE_NO_PAD.encode(id), key, counter: data.counter })
}

/// A sign-in with a passkey, as `navigator.credentials.get()` answered, in the shape of its `toJSON()`.
#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Assertion {
    pub id: String,
    pub response: Signed,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Signed {
    #[serde(rename = "clientDataJSON")]
    pub client_data_json: String,
    #[serde(rename = "authenticatorData")]
    pub authenticator_data: String,
    pub signature: String,
    #[serde(rename = "userHandle", default)]
    pub user_handle: Option<String>,
}

/// Checks an assertion with the passkey's key and last counter, and answers the new counter.
pub fn assert(a: &Assertion, challenge: &str, rp: &RelyingParty, key: &PublicKey, last: u32, verified: bool) -> Result<u32, Refusal> {
    let raw_client = b64(&a.response.client_data_json)?;
    let client_hash = client_data(&raw_client, "webauthn.get", challenge, rp)?;
    let raw = b64(&a.response.authenticator_data)?;
    let data = auth_data(&raw)?;
    check_flags(&data, rp, verified)?;
    let mut signed = raw;
    signed.extend_from_slice(&client_hash);
    if !key.verify(&signed, &b64(&a.response.signature)?) {
        return Err(Refusal::Signature);
    }
    // A counter of 0 on both sides is an authenticator that keeps none (most passkeys that sync).
    if (data.counter != 0 || last != 0) && data.counter <= last {
        return Err(Refusal::Counter);
    }
    Ok(data.counter)
}

/// A user handle as WebAuthn carries it: the account's id, in base64url.
pub fn user_handle(account: &str) -> String {
    URL_SAFE_NO_PAD.encode(account.as_bytes())
}

/// A software authenticator for tests: makes passkeys and signs with them as a browser would.
#[cfg(any(test, feature = "conformance"))]
pub mod soft {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, Ed25519KeyPair, KeyPair};

    pub enum Pair {
        Es256(EcdsaKeyPair),
        Ed25519(Ed25519KeyPair),
    }

    pub struct Authenticator {
        pub id: Vec<u8>,
        pub pair: Pair,
        pub counter: u32,
        pub flags: u8,
        pub rp_id: String,
        pub origin: String,
    }

    impl Authenticator {
        pub fn new(es256: bool, rp: &RelyingParty) -> Authenticator {
            let rng = SystemRandom::new();
            let pair = if es256 {
                let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).expect("key");
                Pair::Es256(EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng).expect("key"))
            } else {
                let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).expect("key");
                Pair::Ed25519(Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("key"))
            };
            let id = crate::token::id().expect("id").into_bytes();
            Authenticator { id, pair, counter: 0, flags: UP | UV, rp_id: rp.id.clone(), origin: rp.origin.clone() }
        }

        fn cose(&self) -> Value {
            let i = |n: i128| Value::Int(n);
            match &self.pair {
                Pair::Es256(p) => {
                    let point = p.public_key().as_ref();
                    Value::Map(vec![
                        (i(1), i(2)),
                        (i(3), i(-7)),
                        (i(-1), i(1)),
                        (i(-2), Value::Bytes(point[1..33].to_vec())),
                        (i(-3), Value::Bytes(point[33..65].to_vec())),
                    ])
                }
                Pair::Ed25519(p) => {
                    Value::Map(vec![(i(1), i(1)), (i(3), i(-8)), (i(-1), i(6)), (i(-2), Value::Bytes(p.public_key().as_ref().to_vec()))])
                }
            }
        }

        fn auth_data(&self, attested: bool) -> Vec<u8> {
            let mut out = digest(&SHA256, self.rp_id.as_bytes()).as_ref().to_vec();
            out.push(if attested { self.flags | AT } else { self.flags });
            out.extend(self.counter.to_be_bytes());
            if attested {
                out.extend([0u8; 16]);
                out.extend(u16::try_from(self.id.len()).expect("short").to_be_bytes());
                out.extend(&self.id);
                out.extend(cbor::encode(&self.cose()));
            }
            out
        }

        fn client(&self, kind: &str, challenge: &str) -> String {
            let json = serde_json::json!({ "type": kind, "challenge": challenge, "origin": self.origin, "crossOrigin": false });
            URL_SAFE_NO_PAD.encode(json.to_string())
        }

        pub fn create(&self, challenge: &str) -> Registration {
            let object = Value::Map(vec![
                (Value::Text("fmt".into()), Value::Text("none".into())),
                (Value::Text("attStmt".into()), Value::Map(vec![])),
                (Value::Text("authData".into()), Value::Bytes(self.auth_data(true))),
            ]);
            Registration {
                id: URL_SAFE_NO_PAD.encode(&self.id),
                response: Attestation {
                    client_data_json: self.client("webauthn.create", challenge),
                    attestation_object: URL_SAFE_NO_PAD.encode(cbor::encode(&object)),
                },
            }
        }

        pub fn get(&mut self, challenge: &str, user: Option<&str>) -> Assertion {
            self.counter = self.counter.saturating_add(1);
            self.sign(challenge, user)
        }

        /// An assertion with the counter as it is.
        pub fn sign(&self, challenge: &str, user: Option<&str>) -> Assertion {
            let client = self.client("webauthn.get", challenge);
            let data = self.auth_data(false);
            let mut signed = data.clone();
            signed.extend(digest(&SHA256, &URL_SAFE_NO_PAD.decode(&client).expect("b64")).as_ref());
            let signature = match &self.pair {
                Pair::Es256(p) => p.sign(&SystemRandom::new(), &signed).expect("sign").as_ref().to_vec(),
                Pair::Ed25519(p) => p.sign(&signed).as_ref().to_vec(),
            };
            Assertion {
                id: URL_SAFE_NO_PAD.encode(&self.id),
                response: Signed {
                    client_data_json: client,
                    authenticator_data: URL_SAFE_NO_PAD.encode(data),
                    signature: URL_SAFE_NO_PAD.encode(signature),
                    user_handle: user.map(user_handle),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::soft::Authenticator;
    use super::*;

    fn rp() -> RelyingParty {
        RelyingParty::from_url("https://mek.example/").expect("rp")
    }

    const CH: &str = "Y2hhbGxlbmdlLWNoYWxsZW5nZS1jaGFsbGVuZ2UtYWE";

    #[test]
    fn the_relying_party_is_an_https_host() {
        assert_eq!(rp(), RelyingParty { id: "mek.example".into(), origin: "https://mek.example".into() });
        assert_eq!(RelyingParty::from_url("https://localhost:8443").map(|r| r.id), Some("localhost".into()));
        for bad in ["http://mek.example", "https://mek.example/app", "https://u@mek.example", "https://", "mek.example"] {
            assert_eq!(RelyingParty::from_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_passkey_registers_and_signs_in_with_either_algorithm() {
        for es256 in [true, false] {
            let mut auth = Authenticator::new(es256, &rp());
            let new = register(&auth.create(CH), CH, &rp(), true).expect("registers");
            assert_eq!(PublicKey::from_stored(&new.key.stored()), Some(new.key.clone()));
            let a = auth.get(CH, Some("acct"));
            assert_eq!(challenge_of(&a.response.client_data_json).as_deref(), Some(CH));
            assert_eq!(assert(&a, CH, &rp(), &new.key, new.counter, true), Ok(1));
            assert_eq!(assert(&a, CH, &rp(), &new.key, 1, true), Err(Refusal::Counter), "a replay");
        }
    }

    #[test]
    fn each_check_refuses_what_it_should() {
        let mut auth = Authenticator::new(true, &rp());
        let good = auth.create(CH);
        let key = register(&good, CH, &rp(), true).expect("registers").key;
        assert_eq!(register(&good, "another", &rp(), true).err(), Some(Refusal::Challenge));
        let elsewhere = RelyingParty { id: "evil.example".into(), origin: "https://evil.example".into() };
        assert_eq!(register(&good, CH, &elsewhere, true).err(), Some(Refusal::Origin));
        let other_rp = RelyingParty { id: "evil.example".into(), origin: "https://mek.example".into() };
        assert_eq!(register(&good, CH, &other_rp, true).err(), Some(Refusal::RpId));
        assert_eq!(register(&Registration { id: "AAAA".into(), ..good.clone() }, CH, &rp(), true).err(), Some(Refusal::Id));
        let a = auth.get(CH, None);
        let mut wrong = good.clone();
        wrong.response.client_data_json = a.response.client_data_json.clone();
        assert_eq!(register(&wrong, CH, &rp(), true).err(), Some(Refusal::Type));

        let other = Authenticator::new(true, &rp());
        let other_key = register(&other.create(CH), CH, &rp(), true).expect("registers").key;
        assert_eq!(assert(&a, CH, &rp(), &other_key, 0, true), Err(Refusal::Signature), "another passkey's key");
        let mut tampered = a.clone();
        tampered.response.signature = URL_SAFE_NO_PAD.encode([0u8; 70]);
        assert_eq!(assert(&tampered, CH, &rp(), &key, 0, true), Err(Refusal::Signature));
        assert_eq!(assert(&a, CH, &rp(), &key, 0, true), Ok(1));

        auth.flags = UP;
        let unverified = auth.get(CH, None);
        assert_eq!(assert(&unverified, CH, &rp(), &key, 1, true), Err(Refusal::Verification));
        assert_eq!(assert(&unverified, CH, &rp(), &key, 1, false), Ok(2), "presence is enough when verification isn't asked");
        auth.flags = 0;
        assert_eq!(assert(&auth.get(CH, None), CH, &rp(), &key, 2, false), Err(Refusal::Presence));
    }

    #[test]
    fn counters_of_zero_are_passkeys_that_keep_none() {
        let auth = Authenticator::new(false, &rp());
        let key = register(&auth.create(CH), CH, &rp(), true).expect("registers").key;
        assert_eq!(assert(&auth.sign(CH, None), CH, &rp(), &key, 0, true), Ok(0));
        assert_eq!(assert(&auth.sign(CH, None), CH, &rp(), &key, 0, true), Ok(0), "again: it keeps none");
        assert_eq!(assert(&auth.sign(CH, None), CH, &rp(), &key, 3, true), Err(Refusal::Counter), "one that kept one stopped");
    }

    #[test]
    fn malformed_parts_are_refused_without_a_panic() {
        let auth = Authenticator::new(true, &rp());
        let good = auth.create(CH);
        let raw = URL_SAFE_NO_PAD.decode(&good.response.attestation_object).expect("b64");
        for cut in 0..raw.len() {
            let mut r = good.clone();
            r.response.attestation_object = URL_SAFE_NO_PAD.encode(&raw[..cut]);
            assert!(register(&r, CH, &rp(), true).is_err(), "cut at {cut}");
        }
        for (client, refusal) in [("!!", Refusal::Encoding), ("e30", Refusal::ClientData)] {
            let mut r = good.clone();
            r.response.client_data_json = client.into();
            assert_eq!(register(&r, CH, &rp(), true).err(), Some(refusal));
        }
        for bytes in [&[][..], &[0u8; 36][..], &[0u8; 37][..]] {
            let _ = auth_data(bytes);
        }
        let mut at = vec![0u8; 32];
        at.push(AT | UP);
        at.extend([0u8; 4 + 16]);
        at.extend([0xff, 0xff]);
        assert!(auth_data(&at).is_err(), "an id longer than allowed");
    }
}

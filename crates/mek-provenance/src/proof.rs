//! What turns a record into evidence: a proof, checked by a [`Verifier`], that the model provider's
//! response contained this very tool call. The hook's own word ([`crate::record::Edit`]) is never enough.
//!
//! - [`NoProvider`] proves nothing. It is the server's default: reseetz's provider proof (zkTLS, #13 to
//!   #15 there) isn't built, so until it is no line is labeled an agent's.
//! - [`Notarized`] accepts a statement signed by a notary mek trusts: "in response `response`, the
//!   provider sent tool call `tool_use_id` asking for `change`". That is the shape a `TLSNotary` or
//!   reseetz attestation reduces to once checked, and what the tests use. Who may notarize is the
//!   owner's open question (docs/verification/provenance.md).

#![deny(clippy::arithmetic_side_effects)]

use crate::key::{Context, PublicKey, Signature, SigningKey};
use crate::record::Edit;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};

/// What a tool call asked for, as the provider's response said it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    /// Replace `old` with `new`: once, where `old` occurs exactly once, or everywhere when `all`.
    Replace { old: String, new: String, all: bool },
    /// Write the whole file.
    Write { content: String },
    /// Delete the file.
    Delete,
}

/// A tool call a verifier accepted: which response it came from, and what it asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProvenCall {
    /// The provider's id for the response, unique per response.
    pub response: String,
    pub tool_use_id: String,
    pub change: Change,
}

impl ProvenCall {
    /// What a proof may back only once: one tool call of one response.
    pub fn key(&self) -> (String, String) {
        (self.response.clone(), self.tool_use_id.clone())
    }
}

/// Checks a record's proof. It must accept a proof only for the record's own tool call.
pub trait Verifier: Send + Sync {
    /// The call `proof` proves for `edit`, or `None`.
    fn verify(&self, edit: &Edit, proof: &[u8]) -> Option<ProvenCall>;
}

/// Proves nothing: no provider proof exists yet.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoProvider;

impl Verifier for NoProvider {
    fn verify(&self, _edit: &Edit, _proof: &[u8]) -> Option<ProvenCall> {
        None
    }
}

/// A notary's statement about one tool call of one response.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Statement {
    /// The provider's host, as the notary saw the TLS session (`api.anthropic.com`).
    pub provider: String,
    pub response: String,
    pub tool: String,
    pub tool_use_id: String,
    pub change: Change,
}

/// A statement and a notary's signature over its exact bytes; the proof a record carries is this
/// struct's JSON.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notarization {
    /// The statement's JSON, base64.
    pub statement: String,
    pub key: PublicKey,
    pub sig: Signature,
}

impl Notarization {
    /// Signs `statement`, as a notary does.
    pub fn sign(statement: &Statement, notary: &SigningKey) -> Notarization {
        let bytes = serde_json::to_vec(statement).expect("a Statement always serializes");
        Notarization { statement: STANDARD.encode(&bytes), key: notary.public(), sig: notary.sign(Context::Notary, &bytes) }
    }

    /// The statement's JSON from a proof's bytes, if they are a notarization; nothing is verified.
    pub fn statement_bytes(proof: &[u8]) -> Option<Vec<u8>> {
        let n: Notarization = serde_json::from_slice(proof).ok()?;
        STANDARD.decode(&n.statement).ok()
    }

    /// The proof bytes a record carries (base64 in [`Edit::proof`]).
    pub fn to_proof(&self) -> String {
        STANDARD.encode(serde_json::to_vec(self).expect("a Notarization always serializes"))
    }
}

/// Accepts statements signed by one of `notaries`, for the record's own tool and tool call.
#[derive(Clone, Debug, Default)]
pub struct Notarized {
    pub notaries: Vec<PublicKey>,
}

impl Verifier for Notarized {
    fn verify(&self, edit: &Edit, proof: &[u8]) -> Option<ProvenCall> {
        let n: Notarization = serde_json::from_slice(proof).ok()?;
        if !self.notaries.contains(&n.key) {
            return None;
        }
        let bytes = STANDARD.decode(&n.statement).ok()?;
        if !n.key.verify(Context::Notary, &bytes, &n.sig) {
            return None;
        }
        let s: Statement = serde_json::from_slice(&bytes).ok()?;
        if s.tool_use_id != edit.tool_use_id || s.tool != edit.tool || s.response.is_empty() {
            return None;
        }
        Some(ProvenCall { response: s.response, tool_use_id: s.tool_use_id, change: s.change })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::record::tests::edit;

    pub(crate) fn statement(tool_use_id: &str, change: Change) -> Statement {
        Statement {
            provider: "api.anthropic.com".into(),
            response: format!("msg_{tool_use_id}"),
            tool: "Edit".into(),
            tool_use_id: tool_use_id.into(),
            change,
        }
    }

    #[test]
    fn a_notarized_proof_proves_only_its_own_call_and_only_for_a_trusted_notary() {
        let (notary, _) = SigningKey::generate().expect("key");
        let (stranger, _) = SigningKey::generate().expect("key");
        let verifier = Notarized { notaries: vec![notary.public()] };
        let change = Change::Replace { old: "a".into(), new: "b".into(), all: false };
        let proof = Notarization::sign(&statement("toolu_1", change.clone()), &notary).to_proof();
        let bytes = STANDARD.decode(&proof).expect("base64");

        let mine = edit("f", Some("a\n"), Some("b\n"), "toolu_1");
        let call = verifier.verify(&mine, &bytes).expect("proves");
        assert_eq!((call.response.as_str(), call.change), ("msg_toolu_1", change.clone()));

        assert_eq!(verifier.verify(&edit("f", Some("a\n"), Some("b\n"), "toolu_2"), &bytes), None, "another call");
        assert_eq!(verifier.verify(&Edit { tool: "Write".into(), ..mine.clone() }, &bytes), None, "another tool");
        assert_eq!(NoProvider.verify(&mine, &bytes), None);
        let forged = STANDARD.decode(Notarization::sign(&statement("toolu_1", change), &stranger).to_proof()).expect("b64");
        assert_eq!(verifier.verify(&mine, &forged), None, "an untrusted notary");
        assert_eq!(verifier.verify(&mine, b"garbage"), None);
    }
}

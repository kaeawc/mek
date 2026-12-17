//! The edit record a hook signs: one file's change by one tool call, as hashes, with the provider proof
//! if it has one. The record is a claim by whoever holds the key; [`Signed::open`] shows only that the
//! key signed these bytes and that they are well formed.
//!
//! On the wire a signed record is `{"payload": base64(record JSON), "key": hex, "sig": hex}`: the
//! signature covers the payload bytes exactly as sent, so nothing has to be canonicalized to check it.

#![deny(clippy::arithmetic_side_effects)]

use crate::key::{Context, PublicKey, Signature, SigningKey};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};

/// The longest signed record accepted, as wire JSON: 1 MiB, most of it for a proof.
pub const MAX_SIGNED: usize = 1 << 20;

/// The longest path, in bytes.
pub const MAX_PATH: usize = 1024;

/// The longest repository name, tool name or tool-use id, in bytes.
pub const MAX_NAME: usize = 200;

/// One file's change by one tool call, as the hook saw it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    /// `owner/name`.
    pub repository: String,
    /// The commit the work started from: 40 or 64 lowercase hex digits.
    pub base: String,
    /// The file, relative to the repository's root.
    pub path: String,
    /// The SHA-256 of the file before the tool call, in lowercase hex; `None` when it didn't exist.
    pub before: Option<String>,
    /// The SHA-256 of the file after the tool call; `None` when the call deleted it.
    pub after: Option<String>,
    /// The tool's name, as the harness gives it (`Edit`, `Write`, ...).
    pub tool: String,
    /// The harness's id for the tool call, which the provider's response carries too.
    pub tool_use_id: String,
    /// The provider proof for the tool call, base64, as a [`crate::proof::Verifier`] reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<String>,
}

/// Why a record was refused.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum RecordError {
    #[error("the signed record is larger than {MAX_SIGNED} bytes")]
    TooLarge,
    #[error("not a signed record: {0}")]
    Malformed(String),
    #[error("the signature doesn't verify with the record's key")]
    BadSignature,
    #[error("the record's {0} isn't valid")]
    Invalid(&'static str),
}

impl Edit {
    /// Checks every field's shape; a record that fails is refused before it is logged.
    pub fn validate(&self) -> Result<(), RecordError> {
        if !valid_repository(&self.repository) {
            return Err(RecordError::Invalid("repository"));
        }
        if !(is_lower_hex(&self.base, 40) || is_lower_hex(&self.base, 64)) {
            return Err(RecordError::Invalid("base"));
        }
        if !valid_path(&self.path) {
            return Err(RecordError::Invalid("path"));
        }
        for (hash, name) in [(&self.before, "before"), (&self.after, "after")] {
            if hash.as_deref().is_some_and(|h| !is_lower_hex(h, 64)) {
                return Err(RecordError::Invalid(name));
            }
        }
        if self.before.is_none() && self.after.is_none() {
            return Err(RecordError::Invalid("before and after"));
        }
        if !valid_name(&self.tool) {
            return Err(RecordError::Invalid("tool"));
        }
        if !valid_name(&self.tool_use_id) {
            return Err(RecordError::Invalid("tool_use_id"));
        }
        if let Some(proof) = &self.proof
            && STANDARD.decode(proof).is_err()
        {
            return Err(RecordError::Invalid("proof"));
        }
        Ok(())
    }

    /// The proof's bytes, if the record has a proof.
    pub fn proof_bytes(&self) -> Option<Vec<u8>> {
        self.proof.as_deref().and_then(|p| STANDARD.decode(p).ok())
    }
}

/// A record and the signature over its exact bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signed {
    /// The record's JSON, base64.
    pub payload: String,
    pub key: PublicKey,
    pub sig: Signature,
}

impl Signed {
    /// Signs `edit` with `key`, as the hook does.
    pub fn sign(edit: &Edit, key: &SigningKey) -> Signed {
        let bytes = serde_json::to_vec(edit).expect("an Edit always serializes");
        Signed { payload: STANDARD.encode(&bytes), key: key.public(), sig: key.sign(Context::Edit, &bytes) }
    }

    /// Reads a signed record from wire JSON, without checking it ([`Signed::open`] does).
    pub fn parse(body: &[u8]) -> Result<Signed, RecordError> {
        if body.len() > MAX_SIGNED {
            return Err(RecordError::TooLarge);
        }
        serde_json::from_slice(body).map_err(|e| RecordError::Malformed(e.to_string()))
    }

    /// The wire JSON. Field order is fixed, so this is also the form the log hashes.
    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a Signed always serializes")
    }

    /// Checks the signature, then reads and validates the record.
    pub fn open(&self) -> Result<Edit, RecordError> {
        let bytes = STANDARD.decode(&self.payload).map_err(|_| RecordError::Malformed("payload isn't base64".into()))?;
        if !self.key.verify(Context::Edit, &bytes, &self.sig) {
            return Err(RecordError::BadSignature);
        }
        let edit: Edit = serde_json::from_slice(&bytes).map_err(|e| RecordError::Malformed(e.to_string()))?;
        edit.validate()?;
        Ok(edit)
    }
}

/// Whether `path` is relative, has no empty, `.` or `..` component, and no control character.
pub fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH
        && !path.starts_with('/')
        && !path.bytes().any(|b| b < 0x20 || b == 0x7f)
        && !path.split('/').any(|c| c.is_empty() || c == "." || c == "..")
}

/// Whether `text` is `owner/name`, as GitHub writes repository names.
pub fn valid_repository(text: &str) -> bool {
    let Some((owner, name)) = text.split_once('/') else { return false };
    let ok = |part: &str| {
        !part.is_empty()
            && !part.chars().all(|c| c == '.')
            && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    text.len() <= MAX_NAME && ok(owner) && ok(name)
}

fn valid_name(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_NAME && text.bytes().all(|b| b.is_ascii_graphic())
}

fn is_lower_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::hex;

    pub(crate) fn edit(path: &str, before: Option<&str>, after: Option<&str>, tool_use_id: &str) -> Edit {
        Edit {
            repository: "tinkworks/mek".into(),
            base: "a".repeat(40),
            path: path.into(),
            before: before.map(|t| hex(&crate::sha256(t.as_bytes()))),
            after: after.map(|t| hex(&crate::sha256(t.as_bytes()))),
            tool: "Edit".into(),
            tool_use_id: tool_use_id.into(),
            proof: None,
        }
    }

    #[test]
    fn a_signed_record_opens_and_a_changed_one_does_not() {
        let (key, _) = SigningKey::generate().expect("key");
        let e = edit("src/lib.rs", Some("a\n"), Some("b\n"), "toolu_1");
        let signed = Signed::sign(&e, &key);
        let wire = signed.to_json();
        let back = Signed::parse(&wire).expect("parses");
        assert_eq!(back.open(), Ok(e.clone()));

        let mut changed = e.clone();
        changed.path = "src/main.rs".into();
        let forged = Signed { payload: STANDARD.encode(serde_json::to_vec(&changed).expect("json")), ..signed.clone() };
        assert_eq!(forged.open(), Err(RecordError::BadSignature));
    }

    #[test]
    fn malformed_records_are_refused() {
        let (key, _) = SigningKey::generate().expect("key");
        let cases: Vec<(Edit, &str)> = vec![
            (Edit { repository: "mek".into(), ..edit("a", Some("x"), None, "t") }, "repository"),
            (Edit { base: "A".repeat(40), ..edit("a", Some("x"), None, "t") }, "base"),
            (edit("../etc/passwd", Some("x"), None, "t"), "path"),
            (edit("/abs", Some("x"), None, "t"), "path"),
            (edit("a", None, None, "t"), "before and after"),
            (Edit { before: Some("zz".into()), ..edit("a", Some("x"), None, "t") }, "before"),
            (edit("a", Some("x"), None, "has space"), "tool_use_id"),
            (Edit { proof: Some("!!".into()), ..edit("a", Some("x"), None, "t") }, "proof"),
        ];
        for (e, field) in cases {
            assert_eq!(Signed::sign(&e, &key).open(), Err(RecordError::Invalid(field)), "{field}");
        }
        assert_eq!(Signed::parse(&vec![b' '; MAX_SIGNED + 1]), Err(RecordError::TooLarge));
        assert!(matches!(Signed::parse(b"{\"payload\":\"\"}"), Err(RecordError::Malformed(_))));
    }

    mod props {
        use super::*;
        use tear_pbt::prelude::*;
        use tear_pbt::property;

        #[test]
        fn garbage_never_panics_and_never_opens() {
            property(gens::vec(gens::u8_range(0..=255), 0..=300), |_cx, bytes: Vec<u8>| {
                if let Ok(signed) = Signed::parse(&bytes) {
                    prop_assert!(signed.open().is_err());
                }
            })
            .check();
        }
    }
}

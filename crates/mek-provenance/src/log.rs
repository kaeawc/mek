//! The append-only log of signed edit records, and the receipts it gives.
//!
//! [`Log::append`] checks a record's signature and shape, stamps its arrival, and checks its proof
//! **once**: a tool call already backed by an earlier entry backs no other (`ProofOnce` in
//! `Provenance.tla`). Records without a valid proof are logged too, as unproven: they are evidence of
//! what the hook said, and they never label a line.
//!
//! The log is an RFC 9162 Merkle tree over `arrival time || signed record`. A [`SignedCheckpoint`] is the
//! log's signature over its size and root; witnesses cosign it ([`crate::witness`]). With a quorum of
//! witnesses set, [`Log::receipt`] answers only for an entry a cosigned checkpoint covers (`Issue` in the
//! model), so every receipt can later be checked against the log's next cosigned checkpoint.

use crate::key::{Context, PublicKey, Signature, SigningKey};
use crate::merkle;
use crate::proof::{ProvenCall, Verifier};
use crate::record::{Edit, RecordError, Signed};
use crate::{Hash, hex, parse_hex};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// A log's signed statement of its size and root.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedCheckpoint {
    /// The log's name, so a checkpoint of one log never passes as another's.
    pub origin: String,
    pub size: u64,
    /// The Merkle root, lowercase hex.
    pub root: String,
    pub sig: Signature,
}

impl SignedCheckpoint {
    /// The bytes the log signs and witnesses cosign.
    pub fn text(&self) -> Vec<u8> {
        format!("mek-provenance log v1\n{}\n{}\n{}\n", self.origin, self.size, self.root).into_bytes()
    }

    pub fn root_hash(&self) -> Option<Hash> {
        parse_hex::<32>(&self.root)
    }

    /// Whether `log_key` signed it.
    pub fn verify(&self, log_key: &PublicKey) -> bool {
        self.root_hash().is_some() && log_key.verify(Context::Checkpoint, &self.text(), &self.sig)
    }
}

/// A witness's cosignature of a checkpoint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cosignature {
    pub witness: PublicKey,
    pub sig: Signature,
}

/// One logged record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub index: u64,
    /// When mek received it, in milliseconds since the epoch: mek's clock, not the hook's.
    pub arrived_ms: u64,
    pub signed: Signed,
    pub edit: Edit,
    /// The tool call its proof proves, if it has a proof that verified and no earlier entry used it.
    pub proven: Option<ProvenCall>,
    pub leaf: Hash,
}

/// What the hook gets back for a record: where it is in the log, and the checkpoint that shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub index: u64,
    pub arrived_ms: u64,
    /// Whether the record's proof proved its tool call when it was logged.
    pub proven: bool,
    pub checkpoint: SignedCheckpoint,
    pub cosignatures: Vec<Cosignature>,
    /// The inclusion proof, lowercase hex hashes.
    pub inclusion: Vec<String>,
}

impl Receipt {
    /// Whether this receipt shows that `signed` is entry `index` of the log `log_key` signs, in a
    /// checkpoint at least `quorum` of `witnesses` cosigned.
    pub fn verify(&self, signed: &Signed, log_key: &PublicKey, witnesses: &[PublicKey], quorum: usize) -> bool {
        if !self.checkpoint.verify(log_key) {
            return false;
        }
        let text = self.checkpoint.text();
        let mut seen: HashSet<PublicKey> = HashSet::new();
        for c in &self.cosignatures {
            if witnesses.contains(&c.witness) && c.witness.verify(Context::Cosign, &text, &c.sig) {
                seen.insert(c.witness);
            }
        }
        if seen.len() < quorum {
            return false;
        }
        let Some(proof) = self.inclusion.iter().map(|h| parse_hex::<32>(h)).collect::<Option<Vec<Hash>>>() else {
            return false;
        };
        let Some(root) = self.checkpoint.root_hash() else { return false };
        let leaf = leaf_of(self.arrived_ms, signed);
        merkle::verify_inclusion(self.index, self.checkpoint.size, &leaf, &proof, &root)
    }
}

/// Why no receipt could be given.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum ReceiptError {
    #[error("there is no entry {0}")]
    NoEntry(u64),
    #[error("entry {0} isn't in a cosigned checkpoint yet")]
    NotYetWitnessed(u64),
}

/// The leaf a record and its arrival time hash to.
pub fn leaf_of(arrived_ms: u64, signed: &Signed) -> Hash {
    let mut data = arrived_ms.to_be_bytes().to_vec();
    data.extend_from_slice(&signed.to_json());
    merkle::leaf_hash(&data)
}

/// The log: entries, their leaf hashes, which tool calls proofs already backed, and the latest
/// cosigned checkpoint.
pub struct Log {
    origin: String,
    key: SigningKey,
    verifier: Box<dyn Verifier>,
    quorum: usize,
    witnesses: Vec<PublicKey>,
    entries: Vec<Entry>,
    leaves: Vec<Hash>,
    used: HashSet<(String, String)>,
    witnessed: Option<(SignedCheckpoint, Vec<Cosignature>)>,
}

impl Log {
    /// An empty log named `origin`, signed with `key`, checking proofs with `verifier`, whose receipts
    /// need `quorum` cosignatures from `witnesses` (0: receipts carry the log's own signature only).
    pub fn new(origin: impl Into<String>, key: SigningKey, verifier: Box<dyn Verifier>, witnesses: Vec<PublicKey>, quorum: usize) -> Log {
        Log {
            origin: origin.into(),
            key,
            verifier,
            quorum,
            witnesses,
            entries: Vec::new(),
            leaves: Vec::new(),
            used: HashSet::new(),
            witnessed: None,
        }
    }

    pub fn public(&self) -> PublicKey {
        self.key.public()
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Logs `signed`, received at `arrived_ms`. Refused only when it isn't a well-formed signed record;
    /// a missing, invalid or reused proof logs it as unproven. Replaying the same entries in order
    /// rebuilds the same log, so storage keeps only `(arrived_ms, signed)`.
    pub fn append(&mut self, signed: Signed, arrived_ms: u64) -> Result<&Entry, RecordError> {
        let edit = signed.open()?;
        let proven = edit
            .proof_bytes()
            .and_then(|bytes| self.verifier.verify(&edit, &bytes))
            .filter(|call| call.tool_use_id == edit.tool_use_id && !self.used.contains(&call.key()));
        if let Some(call) = &proven {
            self.used.insert(call.key());
        }
        let leaf = leaf_of(arrived_ms, &signed);
        let index = u64::try_from(self.entries.len()).expect("fewer than 2^64 entries");
        self.leaves.push(leaf);
        self.entries.push(Entry { index, arrived_ms, signed, edit, proven, leaf });
        Ok(self.entries.last().expect("just pushed"))
    }

    /// The log's signed checkpoint of everything appended so far.
    pub fn checkpoint(&self) -> SignedCheckpoint {
        self.checkpoint_at(self.leaves.len())
    }

    fn checkpoint_at(&self, size: usize) -> SignedCheckpoint {
        let mut cp = SignedCheckpoint {
            origin: self.origin.clone(),
            size: u64::try_from(size).expect("fewer than 2^64 entries"),
            root: hex(&merkle::root(&self.leaves[..size])),
            sig: crate::key::Signature([0; 64]),
        };
        cp.sig = self.key.sign(Context::Checkpoint, &cp.text());
        cp
    }

    /// The proof a witness that last cosigned `from` entries needs for the current checkpoint.
    pub fn consistency(&self, from: u64) -> Option<Vec<Hash>> {
        merkle::consistency_proof(usize::try_from(from).ok()?, &self.leaves)
    }

    /// Keeps `cosignatures` of `checkpoint` as the latest witnessed checkpoint when they meet the quorum
    /// and the checkpoint is this log's and no smaller than the last one kept.
    pub fn witnessed(&mut self, checkpoint: SignedCheckpoint, cosignatures: Vec<Cosignature>) -> bool {
        let Ok(size) = usize::try_from(checkpoint.size) else { return false };
        if size > self.leaves.len() || checkpoint != self.checkpoint_at(size) {
            return false;
        }
        if self.witnessed.as_ref().is_some_and(|(cp, _)| cp.size > checkpoint.size) {
            return false;
        }
        let text = checkpoint.text();
        let good: Vec<Cosignature> = cosignatures
            .into_iter()
            .filter(|c| self.witnesses.contains(&c.witness) && c.witness.verify(Context::Cosign, &text, &c.sig))
            .collect();
        let distinct: HashSet<PublicKey> = good.iter().map(|c| c.witness).collect();
        if distinct.len() < self.quorum {
            return false;
        }
        self.witnessed = Some((checkpoint, good));
        true
    }

    /// The receipt for entry `index`: in the latest cosigned checkpoint when a quorum is set, else in
    /// the current checkpoint.
    pub fn receipt(&self, index: u64) -> Result<Receipt, ReceiptError> {
        let i = usize::try_from(index).map_err(|_| ReceiptError::NoEntry(index))?;
        let entry = self.entries.get(i).ok_or(ReceiptError::NoEntry(index))?;
        let (checkpoint, cosignatures) = if self.quorum == 0 {
            (self.checkpoint(), Vec::new())
        } else {
            match &self.witnessed {
                Some((cp, cos)) if cp.size > index => (cp.clone(), cos.clone()),
                _ => return Err(ReceiptError::NotYetWitnessed(index)),
            }
        };
        let size = usize::try_from(checkpoint.size).expect("checkpoint of this log");
        let inclusion = merkle::inclusion_proof(i, &self.leaves[..size]).expect("index below size");
        Ok(Receipt {
            index,
            arrived_ms: entry.arrived_ms,
            proven: entry.proven.is_some(),
            checkpoint,
            cosignatures,
            inclusion: inclusion.iter().map(|h| hex(h)).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proof::tests::statement;
    use crate::proof::{Change, NoProvider, Notarization, Notarized};
    use crate::record::tests::edit;
    use crate::witness::{Witness, WitnessError};

    struct World {
        user: SigningKey,
        notary: SigningKey,
        log: Log,
        witness: Witness,
    }

    fn world(quorum: usize) -> World {
        let user = SigningKey::generate().expect("key").0;
        let notary = SigningKey::generate().expect("key").0;
        let log_key = SigningKey::generate().expect("key").0;
        let witness = Witness::new(SigningKey::generate().expect("key").0, "mek.test", log_key.public(), None);
        let verifier = Notarized { notaries: vec![notary.public()] };
        let log = Log::new("mek.test", log_key, Box::new(verifier), vec![witness.public()], quorum);
        World { user, notary, log, witness }
    }

    fn proven_record(w: &World, tool_use_id: &str, proof_for: &str) -> Signed {
        let change = Change::Replace { old: "a".into(), new: "b".into(), all: false };
        let proof = Notarization::sign(&statement(proof_for, change), &w.notary).to_proof();
        let e = Edit { proof: Some(proof), ..edit("f", Some("a\n"), Some("b\n"), tool_use_id) };
        Signed::sign(&e, &w.user)
    }

    fn cosign(w: &mut World) -> Result<(), WitnessError> {
        let cp = w.log.checkpoint();
        let from = w.witness.last().map_or(0, |(size, _)| size);
        let proof = w.log.consistency(from).expect("from is within the log");
        let cosig = w.witness.cosign(&cp, &proof)?;
        assert!(w.log.witnessed(cp, vec![cosig]));
        Ok(())
    }

    #[test]
    fn a_proof_backs_one_entry_and_a_proof_for_another_call_backs_none() {
        let mut w = world(0);
        let first = proven_record(&w, "toolu_1", "toolu_1");
        assert!(w.log.append(first.clone(), 1).expect("logged").proven.is_some());
        assert!(w.log.append(first, 2).expect("logged").proven.is_none(), "the same call again");
        assert!(w.log.append(proven_record(&w, "toolu_2", "toolu_1"), 3).expect("logged").proven.is_none(), "a proof for another call");
        let unsigned = Signed { sig: crate::key::Signature([0; 64]), ..proven_record(&w, "toolu_3", "toolu_3") };
        assert_eq!(w.log.append(unsigned, 4).err(), Some(RecordError::BadSignature));
        assert_eq!(w.log.entries().len(), 3);
    }

    #[test]
    fn with_no_provider_nothing_is_proven() {
        let w = world(0);
        let mut log = Log::new("mek.test", SigningKey::generate().expect("key").0, Box::new(NoProvider), vec![], 0);
        assert!(log.append(proven_record(&w, "toolu_1", "toolu_1"), 1).expect("logged").proven.is_none());
    }

    #[test]
    fn a_receipt_waits_for_a_witness_and_then_verifies() {
        let mut w = world(1);
        let rec = proven_record(&w, "toolu_1", "toolu_1");
        w.log.append(rec.clone(), 7).expect("logged");
        assert_eq!(w.log.receipt(0), Err(ReceiptError::NotYetWitnessed(0)));
        assert_eq!(w.log.receipt(1), Err(ReceiptError::NoEntry(1)));
        cosign(&mut w).expect("first cosignature");
        let receipt = w.log.receipt(0).expect("witnessed");
        let witnesses = [w.witness.public()];
        assert!(receipt.verify(&rec, &w.log.public(), &witnesses, 1));
        assert!(receipt.proven);
        assert!(!receipt.verify(&proven_record(&w, "toolu_2", "toolu_2"), &w.log.public(), &witnesses, 1), "another record");
        assert!(!receipt.verify(&rec, &w.user.public(), &witnesses, 1), "another log key");
        assert!(!receipt.verify(&rec, &w.log.public(), &[], 1), "an untrusted witness");
        let round: Receipt = serde_json::from_slice(&serde_json::to_vec(&receipt).expect("json")).expect("parses");
        assert_eq!(round, receipt);
    }

    #[test]
    fn a_log_that_drops_an_entry_gets_no_cosignature() {
        let mut w = world(1);
        for i in 0..3 {
            w.log.append(proven_record(&w, &format!("toolu_{i}"), &format!("toolu_{i}")), i).expect("logged");
        }
        cosign(&mut w).expect("cosigned");
        // A dishonest mek rebuilds its log without entry 1 and adds one more, under the same key.
        let entries: Vec<Entry> = w.log.entries().to_vec();
        let key = std::mem::replace(&mut w.log, Log::new("x", SigningKey::generate().expect("key").0, Box::new(NoProvider), vec![], 0));
        let mut rewritten = Log { entries: Vec::new(), leaves: Vec::new(), used: HashSet::new(), witnessed: None, ..key };
        for e in entries.iter().filter(|e| e.index != 1) {
            rewritten.append(e.signed.clone(), e.arrived_ms).expect("relogged");
        }
        rewritten.append(proven_record(&w, "toolu_9", "toolu_9"), 9).expect("logged");
        let cp = rewritten.checkpoint();
        let proof = rewritten.consistency(3).expect("in range");
        assert_eq!(w.witness.cosign(&cp, &proof), Err(WitnessError::NotAnExtension));
    }

    mod model {
        use super::*;
        use tear_pbt::prelude::*;
        use tear_pbt::property;

        #[derive(Clone, Debug)]
        enum Act {
            /// The user submits a record for call `id` whose proof is for call `proof_for` (or none).
            Submit {
                id: u8,
                proof_for: Option<u8>,
            },
            Cosign,
            Receipt(u8),
        }

        /// `Provenance.tla`'s invariants, on the real log: a proven entry's proof is for its own call
        /// (`AgentOnlyIfProven`), no call backs two entries (`NoResponseCountsTwice`), and every receipt
        /// given stays verifiable after any later cosignature (`ReceiptKeptOrRewriteShows`).
        #[test]
        fn the_log_keeps_the_models_invariants() {
            let act = gens::frequency([
                (
                    6,
                    gens::tuple((gens::u8_range(0..=4), gens::u8_range(0..=5)))
                        .map(|(id, p)| Act::Submit { id, proof_for: (p < 5).then_some(p) }),
                ),
                (2, gens::constant(Act::Cosign)),
                (4, gens::u8_range(0..=8).map(Act::Receipt)),
            ]);
            property(gens::vec(act, 0..=30), |cx, acts: Vec<Act>| {
                let mut w = world(1);
                let mut receipts: Vec<(Signed, Receipt)> = Vec::new();
                for (t, act) in acts.iter().enumerate() {
                    match *act {
                        Act::Submit { id, proof_for } => {
                            let tid = format!("toolu_{id}");
                            let rec = match proof_for {
                                Some(p) => proven_record(&w, &tid, &format!("toolu_{p}")),
                                None => Signed::sign(&edit("f", Some("a\n"), Some("b\n"), &tid), &w.user),
                            };
                            let proven = w.log.append(rec, t as u64).expect("well formed").proven.is_some();
                            if proven {
                                cx.collect("proven");
                            }
                        }
                        Act::Cosign => cosign(&mut w).expect("an honest log always extends"),
                        Act::Receipt(i) => match w.log.receipt(u64::from(i)) {
                            Ok(r) => {
                                let signed = w.log.entries()[usize::from(i)].signed.clone();
                                receipts.push((signed, r));
                                cx.collect("receipt");
                            }
                            Err(ReceiptError::NotYetWitnessed(_)) => cx.collect("not yet witnessed"),
                            Err(ReceiptError::NoEntry(_)) => {}
                        },
                    }
                    let mut keys = HashSet::new();
                    for e in w.log.entries() {
                        if let Some(call) = &e.proven {
                            prop_assert_eq!(&call.tool_use_id, &e.edit.tool_use_id);
                            prop_assert!(keys.insert(call.key()), "a call backs two entries");
                        }
                    }
                    let witnesses = [w.witness.public()];
                    for (signed, r) in &receipts {
                        prop_assert!(r.verify(signed, &w.log.public(), &witnesses, 1));
                        if let Some((size, root)) = w.witness.last() {
                            let proof = merkle::consistency_proof(
                                usize::try_from(r.checkpoint.size).expect("small"),
                                &w.log.leaves[..usize::try_from(size).expect("small")],
                            )
                            .expect("in range");
                            prop_assert!(merkle::verify_consistency(
                                r.checkpoint.size,
                                size,
                                &r.checkpoint.root_hash().expect("hex"),
                                &root,
                                &proof
                            ));
                        }
                    }
                }
            })
            .cover("proven", 20.0)
            .cover("receipt", 10.0)
            .check();
        }
    }
}

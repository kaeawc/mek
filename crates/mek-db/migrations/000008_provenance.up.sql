-- The provenance log (crates/mek-provenance, docs/verification/provenance.md): every signed edit record
-- a hook sent, in log order, with mek's arrival time. Append-only: mek never updates or deletes a row,
-- and the log's Merkle tree and receipts are rebuilt from these rows in `idx` order. `signed` is the
-- record's wire JSON exactly as the log hashed it. `arrived_ms` is milliseconds since the epoch from
-- mek_core::clock::Clock.
CREATE TABLE mek_provenance_record (
    idx         bigint PRIMARY KEY CHECK (idx >= 0),
    arrived_ms  bigint NOT NULL,
    signed      text   NOT NULL
);

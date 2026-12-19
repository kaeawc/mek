-- Passkeys (crates/mek-accounts, docs/accounts.md, step 4). New tables the version before never reads.
-- A passkey's credential id (base64url) is unique across accounts. `public_key` is `es256:` or `ed25519:`
-- and the key in base64; `counter` is the authenticator's signature counter, 0 if it keeps none.
CREATE TABLE mek_account_passkey (
    id          text   PRIMARY KEY,
    account     text   NOT NULL REFERENCES mek_account (id) ON DELETE CASCADE,
    public_key  text   NOT NULL,
    counter     bigint NOT NULL,
    name        text   NOT NULL,
    created_ms  bigint NOT NULL,
    used_ms     bigint
);
CREATE INDEX mek_account_passkey_account ON mek_account_passkey (account);
-- WebAuthn challenges mek issued, by their SHA-256; taken once. `account` is null for a sign-in that names
-- no one until the passkey does. Stale rows go when a new challenge is issued.
CREATE TABLE mek_account_passkey_challenge (
    digest      text   PRIMARY KEY,
    account     text   REFERENCES mek_account (id) ON DELETE CASCADE,
    ceremony    text   NOT NULL CHECK (ceremony IN ('register', 'signin', 'second', 'sudo')),
    created_ms  bigint NOT NULL
);
CREATE INDEX mek_account_passkey_challenge_created ON mek_account_passkey_challenge (created_ms);

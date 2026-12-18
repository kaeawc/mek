-- Two-factor (crates/mek-accounts, docs/accounts.md, step 3). New tables, and a nullable column the
-- version before this never reads, so it keeps working.
-- An authenticator app's secret, sealed with AES-256-GCM under MEK_ACCOUNTS_KEY and the account's id, in
-- base64: `sealed` is the active one, `pending` one shown and not yet confirmed. `last_step` is the TOTP
-- step of the last code accepted; none at or before it is accepted again.
CREATE TABLE mek_account_totp (
    account     text   PRIMARY KEY REFERENCES mek_account (id) ON DELETE CASCADE,
    sealed      text,
    pending     text,
    last_step   bigint,
    enabled_ms  bigint
);
-- Recovery codes not yet used, by their SHA-256 in hex.
CREATE TABLE mek_account_recovery (
    account  text NOT NULL REFERENCES mek_account (id) ON DELETE CASCADE,
    digest   text NOT NULL,
    PRIMARY KEY (account, digest)
);
-- Sign-ins that passed the password and wait for the second factor, by their token's SHA-256; taken once.
CREATE TABLE mek_account_challenge (
    digest      text   PRIMARY KEY,
    account     text   NOT NULL REFERENCES mek_account (id) ON DELETE CASCADE,
    created_ms  bigint NOT NULL
);
-- When the session's person last proved it was them (sudo mode).
ALTER TABLE mek_account_session ADD COLUMN sudo_ms bigint;

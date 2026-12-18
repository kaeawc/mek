-- Links mailed to a person (crates/mek-accounts, docs/accounts.md, step 2), by their token's SHA-256: to
-- verify the address or to reset the password. Taken once. A new table the version before never reads.
CREATE TABLE mek_account_mail_token (
    digest      text   PRIMARY KEY,
    account     text   NOT NULL REFERENCES mek_account (id) ON DELETE CASCADE,
    purpose     text   NOT NULL CHECK (purpose IN ('verify', 'reset')),
    created_ms  bigint NOT NULL
);
CREATE INDEX mek_account_mail_token_account ON mek_account_mail_token (account, purpose);

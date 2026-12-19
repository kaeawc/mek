-- What a person calls a proposed change: a change request or a pull request (crates/mek-ux/src/term.rs,
-- docs/accounts.md). Picked at sign-up, changed in their settings; no row until they pick. A new table
-- the version before never reads.
CREATE TABLE mek_account_term (
    account  text PRIMARY KEY REFERENCES mek_account (id) ON DELETE CASCADE,
    term     text NOT NULL CHECK (term IN ('change-request', 'pull-request'))
);

-- Signing in the command line by a code the person approves on mek's pages (RFC 8628; crates/mek-accounts,
-- docs/accounts.md). A new column with a default and a new table: the version before keeps working.
-- A session the command line holds, sent as a bearer token; the browser's cookie never carries one.
ALTER TABLE mek_account_session ADD COLUMN cli boolean NOT NULL DEFAULT false;
-- A sign-in waiting for its person: the device code's SHA-256 and the code they type. Stale rows go when a
-- new one starts; a decided one goes when the command line asks after it.
CREATE TABLE mek_account_device (
    digest      text    PRIMARY KEY,
    user_code   text    NOT NULL UNIQUE,
    created_ms  bigint  NOT NULL,
    network     text    NOT NULL,
    agent       text,
    state       text    NOT NULL CHECK (state IN ('waiting', 'approved', 'denied')),
    account     text    REFERENCES mek_account (id) ON DELETE CASCADE
);
CREATE INDEX mek_account_device_created ON mek_account_device (created_ms);

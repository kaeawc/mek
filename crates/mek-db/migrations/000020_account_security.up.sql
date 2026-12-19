-- Devices and the security log (crates/mek-accounts, docs/accounts.md, step 5). Nullable columns and a new
-- table the version before never reads, so it keeps working.
-- Where a session signed in from: a short label for the browser and system, and the network (an IPv4
-- address or an IPv6 /64). Shown only to the account's person.
ALTER TABLE mek_account_session ADD COLUMN agent text;
ALTER TABLE mek_account_session ADD COLUMN network text;
-- An account's security log: sign-ins, failures and security changes, kept 90 days (older entries go when
-- a new one is written).
CREATE TABLE mek_account_event (
    id       bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    account  text   NOT NULL REFERENCES mek_account (id) ON DELETE CASCADE,
    at_ms    bigint NOT NULL,
    kind     text   NOT NULL,
    network  text,
    agent    text
);
CREATE INDEX mek_account_event_account ON mek_account_event (account, at_ms);

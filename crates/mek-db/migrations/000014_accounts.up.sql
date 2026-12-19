-- People's accounts (crates/mek-accounts, docs/accounts.md): sign-up and sign-in with an email address and a
-- password. Two new tables; no other refers to them, so the version before this keeps working.
-- `email` is folded to lowercase before it is kept. `password` is an Argon2id PHC string, never a password.
-- Times are milliseconds since the epoch from mek_core::clock::Clock.
CREATE TABLE mek_account (
    id           text   PRIMARY KEY,
    email        text   NOT NULL UNIQUE,
    password     text   NOT NULL,
    created_ms   bigint NOT NULL,
    verified_ms  bigint
);
-- A signed-in browser or device. `digest` is the SHA-256 of its token, in hex: the token itself is never kept.
CREATE TABLE mek_account_session (
    digest      text   PRIMARY KEY,
    account     text   NOT NULL REFERENCES mek_account (id) ON DELETE CASCADE,
    created_ms  bigint NOT NULL,
    seen_ms     bigint NOT NULL
);
CREATE INDEX mek_account_session_account ON mek_account_session (account);

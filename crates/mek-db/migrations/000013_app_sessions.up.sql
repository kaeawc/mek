-- The app's sessions (crates/mek-server/src/sessions.rs, docs/sessions.md): what each of a person's
-- windows showed, so they pick up where they left off. A table of its own; no other refers to it. A
-- person keeps at most 20; the oldest by `seq` goes inside the write that keeps a new one. `text` is
-- mek_ux::session's format, checked before it is kept. `updated_ms` is milliseconds since the epoch
-- from mek_core::clock::Clock.
CREATE SEQUENCE mek_app_session_seq;
CREATE TABLE mek_app_session (
    tenant      text   NOT NULL,
    person      text   NOT NULL,
    id          text   NOT NULL,
    client      text   NOT NULL,
    updated_ms  bigint NOT NULL,
    seq         bigint NOT NULL,
    text        text   NOT NULL,
    PRIMARY KEY (tenant, person, id)
);
CREATE INDEX mek_app_session_newest ON mek_app_session (tenant, person, seq);

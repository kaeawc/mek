-- Requests from strangers (crates/mek-server/src/requests.rs, docs/requests.md): what a person with no
-- role in a tenant asks one of its repositories. A table of its own, apart from everything an agent can
-- read: only the maintainers' route reads it, and no other table refers to it. Names are GitHub's,
-- lowercased. `title` and `body` are stored already cleaned of what could act on a terminal; they are
-- still a stranger's words. `at_ms` is milliseconds since the epoch from mek_core::clock::Clock.
CREATE TABLE mek_stranger_request (
    id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    at_ms       bigint NOT NULL,
    tenant      text   NOT NULL,
    repository  text   NOT NULL,
    title       text   NOT NULL,
    body        text   NOT NULL
);
CREATE INDEX mek_stranger_request_scope ON mek_stranger_request (tenant, repository, id);

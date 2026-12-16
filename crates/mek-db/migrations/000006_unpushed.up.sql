-- Content-addressed blobs and the unpushed-change manifests a local `mek daemon` sends
-- (docs/design.md, "Work that isn't pushed", slice 1). Blobs are tracked-and-changed content only;
-- a change's manifest names its blobs by SHA-256. `created_at` is Unix seconds from
-- mek_core::clock::Clock, so the in-memory and Postgres stores prune identically.

-- One uploaded file, by its SHA-256. The same content in two repositories is one blob.
CREATE TABLE mek_blob (
    hash        text   PRIMARY KEY,
    size        bigint NOT NULL,
    bytes       bytea  NOT NULL,
    created_at  bigint NOT NULL
);

-- One change a daemon sent: the canonical manifest as JSON, its SHA-256 for idempotent replay, and
-- the repository it belongs to (quota and retention are per repository).
CREATE TABLE mek_unpushed_change (
    id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    repository    text   NOT NULL,
    base          text   NOT NULL,
    ref           text   NOT NULL,
    worktree      text   NOT NULL,
    manifest      jsonb  NOT NULL,
    manifest_hash bytea  NOT NULL,
    created_at    bigint NOT NULL,
    CONSTRAINT mek_unpushed_change_once UNIQUE (repository, manifest_hash)
);

CREATE INDEX mek_unpushed_change_repo ON mek_unpushed_change (repository, created_at);

-- Which blobs a change's manifest references, so quota can sum a repository's bytes and pruning can
-- find the blobs a change left unreferenced.
CREATE TABLE mek_unpushed_ref (
    change_id bigint NOT NULL REFERENCES mek_unpushed_change ON DELETE CASCADE,
    hash      text   NOT NULL REFERENCES mek_blob ON DELETE CASCADE,
    PRIMARY KEY (change_id, hash)
);

CREATE INDEX mek_unpushed_ref_hash ON mek_unpushed_ref (hash);

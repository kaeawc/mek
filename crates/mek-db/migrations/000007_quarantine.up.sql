-- Content a scan found a secret in, quarantined by source reference only: never the bytes, the
-- manifest contents or the secret. The source is a safe reference (`blob sha256:<hash>` or
-- `change sha256:<manifest-hash>`), and the report is erk's safe report JSON v1 (version, source,
-- findings, count; a finding has kind, placeholder, label?, start, end). A failed scan stores a
-- null report and a safe reason. `created_at` is Unix seconds from mek_core::clock::Clock, so the
-- in-memory and Postgres stores prune identically.
CREATE TABLE mek_quarantine (
    id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    repository  text   NOT NULL,
    source      text   NOT NULL,
    report      jsonb,
    reason      text,
    created_at  bigint NOT NULL
);

CREATE INDEX mek_quarantine_repo ON mek_quarantine (repository, created_at);

-- Repository settings stored on mek's server (crates/mek-settings, docs/settings.md), decided by the
-- owner on 2026-12-16 in place of `mek.toml`. A row sets one key for a tenant (`repository` = '') or for
-- one of its repositories. Names are GitHub's, lowercased. `key` and `value` are text, not an enum: a
-- mek rolled back past a key it doesn't know skips that row with a warning instead of failing.
CREATE TABLE mek_setting (
    tenant      text NOT NULL,
    repository  text NOT NULL DEFAULT '',
    key         text NOT NULL,
    value       text NOT NULL,
    PRIMARY KEY (tenant, repository, key)
);

-- Every write to mek_setting, written in the same transaction: who, when, which value before and after
-- (NULL: unset). Append-only: mek never updates or deletes a row. `at_ms` is milliseconds since the
-- epoch from mek_core::clock::Clock; `actor` is the principal the API token names.
CREATE TABLE mek_setting_audit (
    id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    at_ms       bigint NOT NULL,
    actor       text   NOT NULL,
    tenant      text   NOT NULL,
    repository  text   NOT NULL DEFAULT '',
    key         text   NOT NULL,
    old_value   text,
    new_value   text
);
CREATE INDEX mek_setting_audit_scope ON mek_setting_audit (tenant, repository, id);

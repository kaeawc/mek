-- The action log (crates/mek-settings `action`, docs/platform.md, issue #78): every action, who did it
-- and on whose behalf, and how to undo it; the irreversible exceptions as a request and the steps that
-- follow it (`of_id`). Append-only: mek never deletes a row nor changes what it says. `followers` is
-- the one column an append updates: on the row it follows, which is how two steps on one action wait
-- for each other under any isolation level. `at_ms` is milliseconds since the epoch from
-- mek_core::clock::Clock. An agent's row always names its person and its grant. `step` and
-- `exception` are text, not enums, so a mek rolled back past a new one still starts and skips the row.
CREATE TABLE mek_action (
    id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    at_ms       bigint NOT NULL,
    person      text   NOT NULL,
    agent       text,
    grant_name  text,
    what        text   NOT NULL,
    target      text   NOT NULL,
    step        text   NOT NULL,
    of_id       bigint REFERENCES mek_action (id),
    undo        text,
    exception   text,
    wait_ms     bigint,
    followers   bigint NOT NULL DEFAULT 0,
    CHECK ((agent IS NULL) = (grant_name IS NULL))
);
CREATE INDEX mek_action_target ON mek_action (target, id);
CREATE INDEX mek_action_of ON mek_action (of_id, id) WHERE of_id IS NOT NULL;

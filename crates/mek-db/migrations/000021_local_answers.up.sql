-- Answers that a developer's own machine reported, signed with a reseetz check receipt (mek-runs `LocalAnswer`).
-- Each is for its own pull request only, and only for a job whose change trusts local answers.
CREATE TABLE mek_run_local (
    id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    -- GitHub's number for the repository.
    repository  bigint      NOT NULL,
    -- 'pull/5': never 'main', whose answers come from mek's machines only.
    scope       text        NOT NULL CONSTRAINT mek_run_local_not_main CHECK (scope <> 'main'),
    -- SHA-256 of everything the answer depends on, computed by mek on the developer's machine.
    inputs      bytea       NOT NULL,
    -- The Ed25519 key that signed the receipt.
    signer      bytea       NOT NULL,
    -- The signed receipt as it came: the evidence, kept.
    receipt     bytea       NOT NULL CONSTRAINT mek_run_local_once UNIQUE,
    outcome     text        NOT NULL CONSTRAINT mek_run_local_outcome_known CHECK (outcome IN ('passed', 'failed')),
    value       jsonb       NOT NULL,
    summary     text        NOT NULL,
    -- Set when the answer was found to be wrong, here and on every job that has it.
    taken_back_at timestamptz,
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX mek_run_local_answers ON mek_run_local (inputs) WHERE outcome = 'passed' AND taken_back_at IS NULL;

-- The local answer a job's answer is, when it is one. No foreign key, as with answer_from. A mek from before this
-- column reads such a job as an answer of its own: a machine's, so only its pull request's jobs may copy it, also
-- those that don't trust local answers, and it takes back only that copy. So after a rollback past this migration,
-- take back every job with local_from set (docs/hosting.md, "Deploys").
ALTER TABLE mek_run_job ADD COLUMN local_from bigint;
CREATE INDEX mek_run_job_local_copies ON mek_run_job (local_from) WHERE local_from IS NOT NULL;

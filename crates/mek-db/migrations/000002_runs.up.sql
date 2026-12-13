-- Runs of pipelines and the jobs they call for (mek-runs). mek_job is something else: mek's own
-- background work.

-- Numbers the starts of mek. Only a later start may take a run over: a mek that is being replaced can't take one
-- back from the new mek.
CREATE SEQUENCE mek_run_boot AS int;

-- One run of the pipeline on one set of files. It is open until it has an outcome.
CREATE TABLE mek_run (
    id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    -- GitHub's number for the repository. A name can be given to another one later, which must not get this one's
    -- answers.
    repository  bigint      NOT NULL,
    -- `owner/name`, only to show it.
    name        text        NOT NULL,
    -- Whose files these are, and so who may use an answer that came from a machine: 'main' is
    -- everyone's, any other value ('pull/5') only its own.
    scope       text        NOT NULL,
    -- The commit that has the files: for a pull request, GitHub's merge of it into main.
    files       text        NOT NULL,
    -- Above 1 when the same files are run again on purpose.
    round       int         NOT NULL DEFAULT 1,
    -- The commit that gets the checks. None for files that aren't in a pull request or on main.
    head        text,
    -- Which start of mek has the run. Only that one may write: the one before may still be stopping.
    epoch       int         NOT NULL,
    outcome     text        CONSTRAINT mek_run_outcome_known
                            CHECK (outcome IN ('passed', 'failed', 'no_answer', 'cancelled')),
    summary     text,
    created_at  timestamptz NOT NULL DEFAULT now(),
    ended_at    timestamptz,
    -- When GitHub knew how it ended. Until then a restart has something left to do.
    told_at     timestamptz,
    CONSTRAINT mek_run_ended CHECK ((outcome IS NULL) = (ended_at IS NULL)),
    CONSTRAINT mek_run_told CHECK (told_at IS NULL OR ended_at IS NOT NULL),
    CONSTRAINT mek_run_once UNIQUE (repository, scope, files, round)
);

CREATE INDEX mek_run_to_do ON mek_run (id) WHERE told_at IS NULL;

-- One call of one of mek's functions. The same call in the same run is the same job.
CREATE TABLE mek_run_job (
    id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    run_id      bigint      NOT NULL REFERENCES mek_run ON DELETE CASCADE,
    function    text        NOT NULL,
    arguments   jsonb       NOT NULL,
    -- SHA-256 of the function and its arguments, which can be too long for an index.
    call        bytea       NOT NULL,
    machine     boolean     NOT NULL,
    -- The start of mek that last called for it. A run's verdict counts only the jobs that its own start called for:
    -- after a deploy the same call can look different, and nobody would ever finish the old one.
    called      int         NOT NULL,
    -- SHA-256 of everything the answer depends on. Without it, the answer is for this run only.
    inputs      bytea,
    attempt     smallint    NOT NULL DEFAULT 1,
    -- 'no_answer': the machine failed, or GitHub did, not the code.
    outcome     text        CONSTRAINT mek_run_job_outcome_known
                            CHECK (outcome IN ('passed', 'failed', 'no_answer', 'cancelled', 'skipped')),
    value       jsonb,
    summary     text,
    -- The job whose answer this is, when it is an earlier one's. No foreign key: it has to stay when that job is
    -- deleted, or the copy would look like an answer of its own.
    answer_from bigint,
    -- Set when the answer was found to be wrong, here and on every copy: it is never used again.
    taken_back_at timestamptz,
    created_at  timestamptz NOT NULL DEFAULT now(),
    ended_at    timestamptz,
    CONSTRAINT mek_run_job_ended CHECK ((outcome IS NULL) = (ended_at IS NULL)),
    CONSTRAINT mek_run_job_once UNIQUE (run_id, call)
);

CREATE INDEX mek_run_job_answers ON mek_run_job (inputs)
    WHERE outcome = 'passed' AND answer_from IS NULL AND taken_back_at IS NULL;
-- To take an answer back, with all its copies.
CREATE INDEX mek_run_job_copies ON mek_run_job (inputs) WHERE outcome = 'passed' AND answer_from IS NOT NULL;

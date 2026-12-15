-- Runs of a repository's default branch that mek watches, and the merges each covers (docs/design.md,
-- red main). mek_run is a run of mek's own pipeline; this is a run of GitHub's Actions.

-- One recorded run of the default branch. A `requested` run replaces the repository's waiting run, so a
-- group of merges collapses to its newest waiting run; a run already going never cancels and is kept,
-- and a completed run is kept.
CREATE TABLE mek_main_run (
    -- GitHub's number for the repository, as in mek_run. A name can be given to another one later.
    repository  bigint      NOT NULL,
    -- `owner/name`, only to show it.
    name        text        NOT NULL,
    -- GitHub's id for the Actions run.
    run         bigint      NOT NULL,
    -- The newest commit the default branch had when GitHub queued the run.
    head_sha    text        NOT NULL,
    -- 'requested' or 'in_progress' while it waits or runs, 'completed' once it has ended.
    status      text        NOT NULL CONSTRAINT mek_main_run_status_known
                            CHECK (status IN ('requested', 'in_progress', 'completed')),
    -- Null until the run has completed.
    conclusion  text        CONSTRAINT mek_main_run_conclusion_known
                            CHECK (conclusion IN ('success', 'failure', 'neutral', 'cancelled', 'skipped', 'timed_out', 'action_required')),
    -- GitHub's run_attempt.
    attempt     int         NOT NULL DEFAULT 1,
    -- The head_sha of the run before it, as recorded when this one was queued: its coverage is
    -- (previous, head_sha]. Null for the first run, which covers from the beginning.
    previous    text,
    created_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (repository, run)
);

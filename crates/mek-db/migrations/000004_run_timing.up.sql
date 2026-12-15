-- The timing of a finished run, as the worker measured it (docs/design.md, "One second"): from the
-- push's `updated_at` to the verdict, and the parts between (webhook delivery, the run, computed
-- jobs). One jsonb object, null until a verdict has been posted for the run. A run with an unknown
-- push time keeps its `push_to_verdict_ms` and `webhook_ms` absent, never zero.
ALTER TABLE mek_run ADD COLUMN timing jsonb;

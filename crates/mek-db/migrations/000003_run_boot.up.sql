-- Numbers the starts of mek. mek_run.epoch is the number of the start that has the run, and only a later start
-- may take it over: a mek that is being replaced can't take a run back from the new one.
CREATE SEQUENCE mek_run_boot AS int;

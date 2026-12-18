-- GitHub's API asks for the checks on a commit (docs/github-api.md): the runs whose checks go on it.
CREATE INDEX mek_run_head ON mek_run (head) WHERE head IS NOT NULL;

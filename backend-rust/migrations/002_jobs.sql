CREATE TABLE jobs (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,
    owner TEXT NOT NULL,
    stage TEXT NOT NULL CHECK(stage IN ('queued','running','done','failed','interrupted')),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    finished_at INTEGER,
    detail TEXT NOT NULL DEFAULT ''
) STRICT;
CREATE UNIQUE INDEX one_active_job ON jobs(kind) WHERE stage IN ('queued','running');

-- Keep foreign keys enabled and move the retention ledger before dropping its parent.
CREATE TEMP TABLE saved_ledger AS SELECT * FROM schedule_copies;
DROP TABLE schedule_copies;
DROP INDEX due;
ALTER TABLE schedules RENAME TO previous_schedules;
CREATE TABLE schedules (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    engine TEXT NOT NULL CHECK(engine IN ('panel','sqlite','mysql','postgres','site')),
    name TEXT NOT NULL,
    owner TEXT NOT NULL,
    minutes INTEGER NOT NULL CHECK(minutes BETWEEN 1 AND 43200),
    daily INTEGER CHECK(daily BETWEEN 0 AND 1439),
    retries INTEGER NOT NULL CHECK(retries BETWEEN 0 AND 3),
    attempt INTEGER NOT NULL DEFAULT 0,
    enabled INTEGER NOT NULL DEFAULT 1,
    running INTEGER NOT NULL DEFAULT 0,
    next_at INTEGER NOT NULL,
    keep_count INTEGER NOT NULL DEFAULT 0 CHECK(keep_count BETWEEN 0 AND 365),
    offsite INTEGER NOT NULL DEFAULT 0 CHECK(offsite IN (0,1)),
    UNIQUE(engine,name)
) STRICT;
CREATE INDEX due ON schedules(enabled,running,next_at);
INSERT INTO schedules SELECT * FROM previous_schedules;
UPDATE sqlite_sequence SET seq=max(seq,coalesce((SELECT seq FROM sqlite_sequence WHERE name='previous_schedules'),0)) WHERE name='schedules';
DROP TABLE previous_schedules;
CREATE TABLE schedule_copies (
    job INTEGER PRIMARY KEY,
    schedule INTEGER NOT NULL REFERENCES schedules(id) ON DELETE CASCADE,
    artifact TEXT NOT NULL
) STRICT;
INSERT INTO schedule_copies SELECT * FROM saved_ledger;
DROP TABLE saved_ledger;
CREATE INDEX schedule_versions ON schedule_copies(schedule,job);

CREATE TABLE deliveries (
 id INTEGER PRIMARY KEY AUTOINCREMENT, channel TEXT NOT NULL, event TEXT NOT NULL,
 payload TEXT NOT NULL, attempt INTEGER NOT NULL DEFAULT 0, due INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;
CREATE INDEX deliveries_due ON deliveries(due);

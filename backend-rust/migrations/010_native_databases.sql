-- Keep foreign keys enabled and move the retention ledger before dropping its parent.
CREATE TEMP TABLE saved_ledger AS SELECT * FROM schedule_copies;
DROP TABLE schedule_copies;
DROP INDEX due;
ALTER TABLE schedules RENAME TO previous_schedules;
CREATE TABLE schedules (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    engine TEXT NOT NULL CHECK(engine IN ('panel','sqlite','mysql','postgres','site','mariadb','pgsql')),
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
    weekdays INTEGER NOT NULL DEFAULT 127 CHECK(weekdays BETWEEN 1 AND 127),
    offset_minutes INTEGER NOT NULL DEFAULT 0 CHECK(offset_minutes BETWEEN -720 AND 840),
    manual INTEGER NOT NULL DEFAULT 0 CHECK(manual IN (0,1)),
    retry_job INTEGER,
    UNIQUE(engine,name)
) STRICT;
CREATE INDEX due ON schedules(enabled,running,next_at);
INSERT INTO schedules SELECT * FROM previous_schedules;
INSERT INTO sqlite_sequence(name,seq)
SELECT 'schedules',seq FROM sqlite_sequence WHERE name='previous_schedules'
AND NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name='schedules');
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

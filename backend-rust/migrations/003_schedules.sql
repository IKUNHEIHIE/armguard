CREATE TABLE schedules (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    engine TEXT NOT NULL CHECK(engine IN ('panel','sqlite','mysql','postgres')),
    name TEXT NOT NULL,
    owner TEXT NOT NULL,
    minutes INTEGER NOT NULL CHECK(minutes BETWEEN 1 AND 43200),
    daily INTEGER CHECK(daily BETWEEN 0 AND 1439),
    retries INTEGER NOT NULL CHECK(retries BETWEEN 0 AND 3),
    attempt INTEGER NOT NULL DEFAULT 0,
    enabled INTEGER NOT NULL DEFAULT 1,
    running INTEGER NOT NULL DEFAULT 0,
    next_at INTEGER NOT NULL,
    UNIQUE(engine,name)
) STRICT;
CREATE INDEX due ON schedules(enabled,running,next_at);

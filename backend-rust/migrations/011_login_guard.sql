CREATE TABLE login_sources (
    ip TEXT PRIMARY KEY,
    failures INTEGER NOT NULL,
    last_failure INTEGER NOT NULL,
    strikes INTEGER NOT NULL,
    blocked_until INTEGER NOT NULL
) STRICT;
CREATE INDEX login_source_age ON login_sources(last_failure);
CREATE TABLE login_trusted (ip TEXT PRIMARY KEY) STRICT;
ALTER TABLE notices ADD COLUMN source_ip TEXT;

ALTER TABLE schedules ADD COLUMN keep_count INTEGER NOT NULL DEFAULT 0 CHECK(keep_count BETWEEN 0 AND 365);
CREATE TABLE schedule_copies (
  job INTEGER PRIMARY KEY,
  schedule INTEGER NOT NULL REFERENCES schedules(id) ON DELETE CASCADE,
  artifact TEXT NOT NULL
) STRICT;
CREATE INDEX schedule_versions ON schedule_copies(schedule,job);
CREATE TABLE security_policy (
  singleton INTEGER PRIMARY KEY CHECK(singleton=1),
  ttl_minutes INTEGER NOT NULL CHECK(ttl_minutes BETWEEN 5 AND 1440),
  max_failures INTEGER NOT NULL CHECK(max_failures BETWEEN 3 AND 10),
  lock_minutes INTEGER NOT NULL CHECK(lock_minutes BETWEEN 1 AND 60),
  single_session INTEGER NOT NULL CHECK(single_session IN (0,1))
) STRICT;
INSERT INTO security_policy VALUES(1,60,5,5,0);

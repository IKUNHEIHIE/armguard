-- Monday is bit 0. Older daily plans are in UTC and run every day.
ALTER TABLE schedules ADD COLUMN weekdays INTEGER NOT NULL DEFAULT 127 CHECK(weekdays BETWEEN 1 AND 127);
ALTER TABLE schedules ADD COLUMN offset_minutes INTEGER NOT NULL DEFAULT 0 CHECK(offset_minutes BETWEEN -720 AND 840);
ALTER TABLE schedules ADD COLUMN manual INTEGER NOT NULL DEFAULT 0 CHECK(manual IN (0,1));
CREATE INDEX schedule_history ON jobs(kind,id DESC);

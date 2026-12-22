-- A failed remote transfer can retry the exact local artifact, across restarts.
ALTER TABLE schedules ADD COLUMN retry_job INTEGER;

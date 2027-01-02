-- The migrator sets user_version after the whole transaction. Preserve the
-- selected lifetime on existing installations, even if it is exactly one hour.
CREATE TABLE security_policy_next (
  singleton INTEGER PRIMARY KEY CHECK(singleton=1),
  ttl_minutes INTEGER NOT NULL DEFAULT 4320 CHECK(ttl_minutes BETWEEN 5 AND 4320),
  max_failures INTEGER NOT NULL CHECK(max_failures BETWEEN 3 AND 10),
  lock_minutes INTEGER NOT NULL CHECK(lock_minutes BETWEEN 1 AND 60),
  single_session INTEGER NOT NULL CHECK(single_session IN (0,1))
) STRICT;
INSERT INTO security_policy_next
SELECT singleton, CASE WHEN (SELECT user_version FROM pragma_user_version) = 0 THEN 4320 ELSE ttl_minutes END,
       max_failures, lock_minutes, single_session
FROM security_policy;
DROP TABLE security_policy;
ALTER TABLE security_policy_next RENAME TO security_policy;

CREATE TABLE panel_settings (
  singleton INTEGER PRIMARY KEY CHECK(singleton=1),
  tab_title TEXT NOT NULL DEFAULT '' CHECK(length(tab_title)<=48)
) STRICT;
INSERT INTO panel_settings(singleton) VALUES(1);

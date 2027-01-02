use crate::error::{Error, Result};
use rusqlite::{Connection, TransactionBehavior};
use std::{
    fs, io,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::Mutex;

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/001_identity.sql"),
    include_str!("../migrations/002_jobs.sql"),
    include_str!("../migrations/003_schedules.sql"),
    include_str!("../migrations/004_policies.sql"),
    include_str!("../migrations/005_access.sql"),
    include_str!("../migrations/006_monitor.sql"),
    include_str!("../migrations/007_site_backups.sql"),
    include_str!("../migrations/008_calendar.sql"),
    include_str!("../migrations/009_offsite_retries.sql"),
    include_str!("../migrations/010_native_databases.sql"),
    include_str!("../migrations/011_login_guard.sql"),
    include_str!("../migrations/012_panel_settings.sql"),
];

#[derive(Clone)]
pub struct Db {
    _lock: Arc<fs::File>,
    conn: Arc<Mutex<Connection>>,
    pub root: Arc<PathBuf>,
}

impl Db {
    pub fn open(root: &Path) -> Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root)?;
        // systemd may expose DynamicUser state through /var/lib/private.
        let resolved = root.canonicalize()?;
        let root = resolved.as_path();
        let meta = fs::symlink_metadata(root)?;
        if !meta.is_dir() || meta.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "state must be a private directory (0700)",
            )
            .into());
        }
        let lock = fs::File::open(root)?;
        // A concurrent fork may briefly retain the old descriptor until exec.
        // Bound the retry so a second live instance still fails promptly.
        let mut retries = 5;
        loop {
            match rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => break,
                Err(rustix::io::Errno::AGAIN) if retries > 0 => {
                    retries -= 1;
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => return Err(Error::internal(e)),
            }
        }
        let mut conn = Connection::open(root.join("panel.sqlite3"))?;
        conn.busy_timeout(Duration::from_secs(3))?;
        conn.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")?;
        migrate(&mut conn, MIGRATIONS)?;
        conn.execute_batch("CREATE TEMP TABLE login_puzzles(
            ip TEXT PRIMARY KEY,name TEXT,id TEXT,x INTEGER,expires INTEGER)")?;
        Ok(Self {
            _lock: Arc::new(lock),
            conn: Arc::new(Mutex::new(conn)),
            root: Arc::new(root.to_owned()),
        })
    }

    // Serialize short SQL operations without blocking the HTTP runtime.
    pub async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let mut guard = self.conn.clone().lock_owned().await;
        tokio::task::spawn_blocking(move || f(&mut guard))
            .await
            .map_err(Error::internal)?
    }
}

fn migrate(conn: &mut Connection, scripts: &[&str]) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: usize = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > scripts.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "database schema is newer than this release",
        )
        .into());
    }
    for script in &scripts[version..] {
        tx.execute_batch(script)?;
    }
    tx.pragma_update(None, "user_version", scripts.len())?;
    tx.commit()?;
    Ok(())
}

pub fn audit(c: &Connection, user: &str, action: &str, target: &str, status: &str) -> Result<()> {
    c.execute(
        "INSERT INTO audit(username,action,target,status) VALUES (?,?,?,?)",
        [user, action, target, status],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn three_day_default_preserves_existing_session_policy() {
        for existing in [None, Some(60), Some(123)] {
            let mut db=Connection::open_in_memory().unwrap();
            db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;").unwrap();
            if let Some(minutes)=existing {
                migrate(&mut db, &MIGRATIONS[..11]).unwrap();
                db.execute("UPDATE security_policy SET ttl_minutes=?,single_session=1", [minutes]).unwrap();
            }
            migrate(&mut db, MIGRATIONS).unwrap();
            let row:(i64,bool)=db.query_row("SELECT ttl_minutes,single_session FROM security_policy", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
            assert_eq!(row,(existing.unwrap_or(4320),existing.is_some()));
            db.execute("UPDATE security_policy SET ttl_minutes=4320", []).unwrap();
            assert!(db.execute("UPDATE security_policy SET ttl_minutes=4321", []).is_err());
            assert!(db.execute("UPDATE security_policy SET ttl_minutes=4", []).is_err());
        }
    }

    #[test]
    fn native_upgrade_preserves_container_plans_and_retry_state() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        migrate(&mut db, &MIGRATIONS[..9]).unwrap();
        db.execute_batch("INSERT INTO schedules(engine,name,owner,minutes,retries,next_at,weekdays,offset_minutes,manual,retry_job)
            VALUES('postgres','app','admin',1440,1,42,5,480,1,99);
            INSERT INTO schedule_copies VALUES(33,1,'old');
            UPDATE sqlite_sequence SET seq=7 WHERE name='schedules';").unwrap();
        migrate(&mut db, MIGRATIONS).unwrap();
        db.execute_batch(
            "INSERT INTO schedules(engine,name,owner,minutes,retries,next_at)
            VALUES('pgsql','app','admin',1440,0,1),('mariadb','app','admin',1440,0,2);",
        )
        .unwrap();
        let preserved: i64 = db.query_row("SELECT retry_job FROM schedules JOIN schedule_copies ON schedule=id
            WHERE engine='postgres' AND manual=1 AND weekdays=5 AND offset_minutes=480 AND artifact='old'
            AND (SELECT max(id) FROM schedules)=9", [], |row| row.get(0)).unwrap();
        assert_eq!(preserved, 99);
    }

    #[test]
    fn site_migration_preserves_schedule_ledger() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        migrate(&mut db, &MIGRATIONS[..6]).unwrap();
        db.execute_batch("INSERT INTO schedules(id,engine,name,owner,minutes,retries,next_at,keep_count,offsite) VALUES(5,'panel','','admin',30,2,12,7,1);
            INSERT INTO schedule_copies VALUES(2,5,'snapshot');").unwrap();
        migrate(&mut db, MIGRATIONS).unwrap();
        assert_eq!(db.query_row("SELECT keep_count FROM schedules JOIN schedule_copies ON schedule=id WHERE offsite=1 AND artifact='snapshot'", [], |r| r.get::<_, i64>(0)).unwrap(),7);
        db.execute_batch("INSERT INTO schedules(engine,name,owner,minutes,retries,next_at) VALUES('site','example.org','admin',15,0,33); DELETE FROM schedules WHERE id=5").unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM schedule_copies", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn upgrades_once_and_retains_records() {
        let mut db = Connection::open_in_memory().unwrap();
        migrate(&mut db, &MIGRATIONS[..1]).unwrap();
        audit(&db, "tester", "test", "item", "success").unwrap();
        for _ in 0..2 {
            migrate(&mut db, MIGRATIONS).unwrap();
        }
        assert_eq!(
            db.query_row("SELECT count(*) FROM audit", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert!(db.prepare("SELECT * FROM jobs").is_ok());
    }
    #[test]
    fn failed_migration_rolls_back_and_downgrade_is_refused() {
        let mut db = Connection::open_in_memory().unwrap();
        assert!(migrate(&mut db, &[MIGRATIONS[0], "BROKEN SQL"]).is_err());
        assert!(db.prepare("SELECT * FROM users").is_err());
        migrate(&mut db, MIGRATIONS).unwrap();
        assert!(migrate(&mut db, &MIGRATIONS[..1]).is_err());
    }

    #[tokio::test]
    async fn persists_on_disk_and_enforces_foreign_keys() {
        let path = std::env::temp_dir().join(format!(
            "ag-store-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let db = Db::open(&path).unwrap();
        db.run(|c| {
            audit(c, "tester", "test", "disk", "success")?;
            assert!(c
                .execute(
                    "INSERT INTO sessions(digest,user_id,expires_at) VALUES(zeroblob(32),99,1)",
                    []
                )
                .is_err());
            Ok(())
        })
        .await
        .unwrap();
        drop(db);
        let db = Db::open(&path).unwrap();
        db.run(|c| {
            assert_eq!(
                c.query_row("SELECT target FROM audit", [], |r| r.get::<_, String>(0))?,
                "disk"
            );
            assert_eq!(
                c.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?,
                "ok"
            );
            Ok(())
        })
        .await
        .unwrap();
        drop(db);
        fs::remove_file(path.join("panel.sqlite3")).unwrap();
        fs::remove_dir(path).unwrap();
    }
}

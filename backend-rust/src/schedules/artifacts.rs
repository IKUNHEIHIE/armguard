//! Scheduled backup creation, reuse of a pending upload, and retention.
use super::{audit, params, Db, Error, Request, Result, Run, BAD};

pub(super) async fn perform(db: &Db, r: &Run) -> std::result::Result<String, String> {
    let owner = r.owner.clone();
    let allowed=db.run(move|c|Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE username=? AND role='admin' AND enabled=1)",[owner],|r|r.get::<_,bool>(0))?)).await.map_err(|e|e.1)?;
    if !allowed {
        return Err("计划所有者已失去权限".into());
    }
    if let Some(job) = r.retry_job {
        let schedule = r.id;
        return db
            .run(move |c| {
                Ok(c.query_row(
                    "SELECT artifact FROM schedule_copies WHERE schedule=? AND job=?",
                    params![schedule, job],
                    |row| row.get(0),
                )?)
            })
            .await
            .map_err(|_| "异地重试找不到原备份，请核对本地记录".into());
    }
    match r.engine.as_str() {
        "panel" => {
            let root = db.root.clone();
            let id = r.job;
            tokio::task::spawn_blocking(move || crate::jobs::snapshot(&root, id))
                .await
                .map_err(|_| "备份中断")?
                .map_err(|e| e.1.to_owned())
        }
        "site" => crate::hosting::backup_site(db, r.name.clone())
            .await
            .map(|key| format!("{key}.agsite"))
            .map_err(|e| e.1.to_owned()),
        "sqlite" => {
            let data = crate::databases::backup_named(db.clone(), r.owner.clone(), r.name.clone())
                .await
                .map_err(|e| e.1)?;
            data.0["data"]["file_name"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| "缺少备份文件名".to_string())
        }
        "mariadb" | "pgsql" | "mysql" | "postgres" => {
            let res = crate::operations::invoke(Request {
                engine: r.engine.clone(),
                action: "backup".into(),
                name: Some(r.name.clone()),
                ..Default::default()
            })
            .await
            .map_err(|e| e.1)?;
            if res.code != 0 {
                return Err(res.message);
            }
            res.data["id"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| "缺少备份标识".to_string())
        }
        _ => Err("无效任务".into()),
    }
}
// Only artifacts registered by this exact schedule may be removed. Manual and
// pre-migration copies never enter this ledger. A failed backup cannot trigger pruning.
pub(super) async fn retain(db: &Db, run: &Run, file: String) -> Result<usize> {
    let (schedule, job, keep) = (run.id, run.retry_job.unwrap_or(run.job), run.keep);
    let manual = run.manual;
    let expired=db.run(move|c|{
        c.execute("INSERT INTO schedule_copies(job,schedule,artifact) VALUES(?,?,?) ON CONFLICT(job) DO NOTHING",params![job,schedule,file])?;
        // A manual run must not prune an automatic run's pending upload.
        if keep==0 || (manual&&c.query_row("SELECT retry_job IS NOT NULL FROM schedules WHERE id=?",[schedule],|row| row.get::<_,bool>(0))?){return Ok(Vec::new())}
        let mut stmt=c.prepare("SELECT job,artifact FROM schedule_copies WHERE schedule=? ORDER BY job DESC LIMIT 32 OFFSET ?")?;
        let rows=stmt.query_map([schedule,keep],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }).await?;
    let count = expired.len();
    for (old_id, artifact) in expired {
        let result = prune(db, run, old_id, artifact).await;
        let owner = run.owner.clone();
        let target = format!("计划 #{schedule} · 任务 #{old_id}");
        let success = result.is_ok();
        db.run(move |c| {
            let tx = c.transaction()?;
            if success {
                tx.execute(
                    "DELETE FROM schedule_copies WHERE schedule=? AND job=?",
                    [schedule, old_id],
                )?;
            }
            audit(
                &tx,
                &owner,
                "backup_prune",
                &target,
                if success { "success" } else { "failed" },
            )?;
            tx.commit()?;
            Ok(())
        })
        .await?;
        result?;
    }
    Ok(count)
}
async fn prune(db: &Db, run: &Run, job: i64, file: String) -> Result<()> {
    let valid = |k: &str| k.len() == 64 && k.bytes().all(|x| x.is_ascii_hexdigit());
    let path = match run.engine.as_str() {
        "panel"
            if file
                .strip_prefix(&format!("panel-{job}-"))
                .and_then(|n| n.strip_suffix(".sqlite3"))
                .is_some_and(valid) =>
        {
            db.root.join("backups").join(file)
        }
        "site"
            if file
                .strip_suffix(".json")
                .or_else(|| file.strip_suffix(".agsite"))
                .is_some_and(valid) =>
        {
            db.root.join("site-copies").join(file)
        }
        "sqlite"
            if crate::databases::valid_name(&run.name)
                && file.strip_suffix(".db").is_some_and(valid) =>
        {
            db.root.join("databases/backups").join(&run.name).join(file)
        }
        "mariadb" | "pgsql" | "mysql" | "postgres" if valid(&file) => {
            let res = crate::operations::invoke(Request {
                engine: run.engine.clone(),
                action: "prune".into(),
                name: Some(run.name.clone()),
                id: Some(file),
                ..Default::default()
            })
            .await?;
            if res.code != 0 {
                return Err(Error::invalid("备份清理失败"));
            }
            return Ok(());
        }
        _ => return Err(BAD),
    };
    match tokio::task::spawn_blocking(move || std::fs::remove_file(path))
        .await
        .map_err(Error::internal)?
    {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

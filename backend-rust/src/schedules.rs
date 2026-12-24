//! Backups are the only allowed scheduled operations. One worker serializes runs.
use crate::{
    auth::User,
    db::{audit, Db},
    error::{ok, Api, Error, Result},
    ops_protocol::Request,
};
use axum::{extract::State, http::StatusCode, Extension, Json};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    action: String,
    job: Option<i64>,
    id: Option<i64>,
    engine: Option<String>,
    name: Option<String>,
    minutes: Option<i64>,
    daily: Option<i64>,
    weekdays: Option<i64>,
    offset: Option<i64>,
    retries: Option<i64>,
    keep: Option<i64>,
    offsite: Option<bool>,
}
static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();
const BAD: Error = Error(StatusCode::BAD_REQUEST, "请检查备份目标、间隔和重试次数");
const CONFLICT: Error = Error(
    StatusCode::CONFLICT,
    "计划不存在、正在执行或状态已变更，请刷新后重试",
);
fn next(now: i64, minutes: i64, daily: Option<i64>, weekdays: i64, offset: i64) -> i64 {
    let Some(m) = daily else {
        return now + minutes * 60;
    };
    // Epoch day zero was a Thursday. A fixed offset keeps the same wall time across hosts.
    let first = (now + offset * 60).div_euclid(86400);
    for day in first..=first + 7 {
        let at = day * 86400 + (m - offset) * 60;
        if at > now && weekdays & (1 << (day + 3).rem_euclid(7)) != 0 {
            return at;
        }
    }
    unreachable!("weekdays CHECK requires a nonempty week")
}
pub async fn list(State(db): State<Db>, Extension(user): Extension<User>) -> Api {
    user.admin()?;
    let rows=db.run(|c|{
        let mut stmt=c.prepare("SELECT schedules.id,engine,name,minutes,daily,retries,attempt,enabled,running,next_at,
          CASE WHEN j.stage='interrupted' AND j.detail=? THEN 'cancelled' ELSE j.stage END,keep_count,(SELECT count(*) FROM schedule_copies WHERE schedule=schedules.id),offsite,weekdays,offset_minutes,manual,j.detail,j.finished_at
          FROM schedules LEFT JOIN jobs j ON j.id=(SELECT id FROM jobs WHERE kind='schedule_'||schedules.id ORDER BY id DESC LIMIT 1) ORDER BY schedules.id DESC")?;
        let rows=stmt.query_map([crate::jobs::CANCELLED],|r|Ok(json!({
            "id":r.get::<_,i64>(0)?,"engine":r.get::<_,String>(1)?,"name":r.get::<_,String>(2)?,
            "minutes":r.get::<_,i64>(3)?,"daily":r.get::<_,Option<i64>>(4)?,"retries":r.get::<_,i64>(5)?,
            "attempt":r.get::<_,i64>(6)?,"enabled":r.get::<_,bool>(7)?,"running":r.get::<_,bool>(8)?,
            "next_at":r.get::<_,i64>(9)?,"last":r.get::<_,Option<String>>(10)?,"keep":r.get::<_,i64>(11)?,"tracked":r.get::<_,i64>(12)?,"offsite":r.get::<_,bool>(13)?,"weekdays":r.get::<_,i64>(14)?,"offset":r.get::<_,i64>(15)?,"manual":r.get::<_,bool>(16)?,"detail":r.get::<_,Option<String>>(17)?,"finished":r.get::<_,Option<i64>>(18)?
        })))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }).await?;
    ok(json!({"list":rows,"vault":crate::vault::ready()}))
}
// The manual flag and its queue entry are changed within the same transaction.
// A stale browser cannot cancel a later request for the same schedule.
fn queue(tx: &rusqlite::Transaction<'_>, id: i64, retry: Option<i64>) -> Result<()> {
    let kind = format!("schedule_{id}");
    if let Some(previous) = retry {
        let valid:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE id=? AND kind=? AND stage IN ('failed','interrupted') AND detail<>? AND id=(SELECT MAX(id) FROM jobs WHERE kind=?))",params![previous,kind,crate::jobs::CANCELLED,kind],|r|r.get(0))?;
        if !valid {
            return Err(CONFLICT);
        }
    }
    if tx.execute("UPDATE schedules SET manual=1 WHERE id=? AND running=0 AND manual=0 AND (enabled=0 OR next_at>unixepoch()) AND (? OR attempt=0)",params![id,retry.is_none()])?!=1 {
        return Err(CONFLICT)
    }
    tx.execute("INSERT INTO jobs(kind,owner,stage,detail) SELECT ?,owner,'queued',CASE WHEN engine='panel' THEN '面板备份' ELSE engine||' · '||name END||' · 手动执行' FROM schedules WHERE id=?",params![kind,id])?;
    Ok(())
}

fn cancel_queued(tx: &rusqlite::Transaction<'_>, id: i64, job: i64) -> Result<()> {
    if tx.execute("UPDATE jobs SET stage='interrupted',finished_at=unixepoch(),detail=? WHERE id=? AND kind=? AND stage='queued'",params![crate::jobs::CANCELLED,job,format!("schedule_{id}")])?!=1 ||
       tx.execute("UPDATE schedules SET manual=0 WHERE id=? AND manual=1 AND running=0",[id])?!=1 {
        return Err(CONFLICT)
    }
    Ok(())
}

pub async fn change(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Json(req): Json<Change>,
) -> Api {
    user.admin()?;
    let id=db.run(move|c|{
        let tx=c.transaction()?;
        let now=tx.query_row("SELECT unixepoch()",[],|r|r.get::<_,i64>(0))?;
        let id=if matches!(req.action.as_str(),"create"|"edit"){
            if req.offsite==Some(true)&&!crate::vault::ready(){return Err(Error::invalid("请先配置加密存储"))}
            if req.keep.is_some_and(|k|!(0..=365).contains(&k)){return Err(Error::invalid("保留数量应为 0 至 365"))}
            let minutes=req.minutes.unwrap_or(1440);
            let retries=req.retries.unwrap_or(1);
            if !(1..=43200).contains(&minutes)||!(0..=3).contains(&retries)||req.daily.is_some_and(|m|!(0..1440).contains(&m)){return Err(BAD)}
            let days=req.weekdays.unwrap_or(127);
            let offset=req.offset.unwrap_or(0);
            if !(1..=127).contains(&days)||!(-720..=840).contains(&offset){return Err(BAD)}
            let due=next(now,minutes,req.daily,days,offset);
            if req.action=="create"{
                let engine=req.engine.ok_or(BAD)?;
                let name=req.name.unwrap_or_default();
                let valid=match engine.as_str(){
                    "panel"=>name.is_empty(),
                    "site"=>crate::hosting_protocol::domain_valid(&name),
                    "sqlite"=>crate::databases::valid_name(&name),
                    "mariadb"|"pgsql"|"mysql"|"postgres"=>crate::ops_protocol::name_valid(&name),
                    _=>false,
                };
                if !valid{return Err(BAD)}
                if tx.execute("INSERT INTO schedules(engine,name,owner,minutes,daily,retries,next_at,keep_count,offsite,weekdays,offset_minutes) VALUES(?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT DO NOTHING",
                    params![engine,name,user.name,minutes,req.daily,retries,due,req.keep.unwrap_or_default(),req.offsite.unwrap_or_default(),days,offset])?==0{return Err(Error(StatusCode::CONFLICT,"该目标已有备份计划，请编辑现有计划"))}
                tx.last_insert_rowid()
            }else{
                let id=req.id.ok_or(BAD)?;
                if tx.execute("UPDATE schedules SET minutes=?,daily=?,retries=?,next_at=?,keep_count=COALESCE(?,keep_count),offsite=COALESCE(?,offsite),weekdays=?,offset_minutes=?,attempt=0,retry_job=NULL WHERE id=? AND running=0 AND manual=0",params![minutes,req.daily,retries,due,req.keep,req.offsite,days,offset,id])?!=1{return Err(CONFLICT)}
                id
            }
        }else{
            let id=req.id.ok_or(BAD)?;
            let changed=match req.action.as_str(){
                "remove"=>tx.execute("DELETE FROM schedules WHERE id=? AND running=0 AND manual=0",[id])?,
                "pause"=>tx.execute("UPDATE schedules SET enabled=0,attempt=0,retry_job=NULL WHERE id=? AND running=0 AND manual=0 AND enabled=1",[id])?,
                "resume"=>{
                    let (minutes,daily,days,offset)=tx.query_row("SELECT minutes,daily,weekdays,offset_minutes FROM schedules WHERE id=?",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?.ok_or(CONFLICT)?;
                    tx.execute("UPDATE schedules SET enabled=1,next_at=? WHERE id=? AND running=0 AND manual=0 AND enabled=0",[next(now,minutes,daily,days,offset),id])?
                }
                "run"=>{queue(&tx,id,None)?;1},
                "retry"=>{queue(&tx,id,Some(req.job.ok_or(BAD)?))?;1},
                "cancel"=>{cancel_queued(&tx,id,req.job.ok_or(BAD)?)?;1},
                _=>return Err(BAD)
            };
            if changed!=1{return Err(CONFLICT)}
            id
        };
        audit(&tx,&user.name,&format!("schedule_{}",req.action),&id.to_string(),"success")?;
        tx.commit()?;
        Ok(id)
    }).await?;
    WAKE.notify_one();
    ok(json!({"id":id}))
}

struct Run {
    id: i64,
    engine: String,
    name: String,
    owner: String,
    minutes: i64,
    daily: Option<i64>,
    attempt: i64,
    retries: i64,
    job: i64,
    retry_job: Option<i64>,
    keep: i64,
    offsite: bool,
    label: String,
    weekdays: i64,
    offset: i64,
    manual: bool,
}
async fn claim(db: &Db) -> Result<Option<Run>> {
    db.run(|c|{
        let tx=c.transaction()?;
        let due=tx.query_row("SELECT id,engine,name,owner,minutes,daily,attempt,retries,unixepoch(),keep_count,offsite,weekdays,offset_minutes,manual,retry_job FROM schedules
          WHERE running=0 AND (manual=1 OR (enabled=1 AND next_at<=unixepoch())) ORDER BY manual DESC,next_at,id LIMIT 1",[],|r|{
            let engine=r.get::<_,String>(1)?;
            let name=r.get::<_,String>(2)?;
            let mut label=if engine=="panel"{"面板备份".to_string()}else{format!("{engine} · {name}")};
            let manual=r.get::<_,bool>(13)?;
            if manual{label+=" · 手动执行"}
            Ok((Run{manual,retry_job:if manual{None}else{r.get(14)?},weekdays:r.get(11)?,offset:r.get(12)?,id:r.get(0)?,engine,name,owner:r.get(3)?,minutes:r.get(4)?,daily:r.get(5)?,attempt:if manual{0}else{r.get(6)?},retries:r.get(7)?,job:0,keep:r.get(9)?,offsite:r.get(10)?,label},r.get::<_,i64>(8)?))
        }).optional()?;
        let Some((mut run,now))=due else{return Ok(None)};
        tx.execute("UPDATE schedules SET running=1,manual=0,next_at=CASE WHEN manual=1 THEN next_at ELSE ? END WHERE id=?",params![next(now,run.minutes,run.daily,run.weekdays,run.offset),run.id])?;
        let kind=format!("schedule_{}",run.id);
        let queued=if run.manual {
            tx.query_row("SELECT id FROM jobs WHERE stage='queued' AND kind=?",[&kind],|r|r.get::<_,i64>(0)).optional()?
        }else{None};
        run.job=if let Some(id)=queued {
            tx.execute("UPDATE jobs SET stage='running' WHERE id=?",[id])?;
            id
        }else{
            tx.execute("INSERT INTO jobs(kind,owner,stage,detail) VALUES(?,?,'running',?)",params![kind,run.owner,run.label])?;
            tx.last_insert_rowid()
        };
        tx.commit()?;
        Ok(Some(run))
    }).await
}
async fn perform(db: &Db, r: &Run) -> std::result::Result<String, String> {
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
async fn retain(db: &Db, run: &Run, file: String) -> Result<usize> {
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
async fn finish(db: &Db, r: Run, error: Option<String>) -> Result<()> {
    db.run(move |c| {
        let tx = c.transaction()?;
        let retry = !r.manual && error.is_some() && r.attempt < r.retries;
        if error.is_some() && !retry {
            crate::notify::enqueue(
                &tx,
                "backup_failed",
                json!({"schedule":r.id,"job":r.job,"engine":r.engine}),
            )?;
        }
        let (stage, status, msg) = match error {
            Some(e) => ("failed", "failed", e),
            None => ("done", "success", "成功".into()),
        };
        let detail = format!(
            "{} · 第 {} 次 · {}{}",
            r.label,
            r.attempt + 1,
            msg,
            if retry { " · 10 秒后重试" } else { "" }
        );
        tx.execute(
            "UPDATE jobs SET stage=?,detail=?,finished_at=unixepoch() WHERE id=?",
            params![stage, detail, r.job],
        )?;
        let now = tx.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
        let due = if retry {
            now + 10
        } else {
            next(now, r.minutes, r.daily, r.weekdays, r.offset)
        };
        if r.manual {
            tx.execute("UPDATE schedules SET running=0 WHERE id=?", [r.id])?;
        } else {
            tx.execute(
                "UPDATE schedules SET running=0,attempt=?,next_at=?,retry_job=? WHERE id=?",
                params![
                    if retry { r.attempt + 1 } else { 0 },
                    due,
                    if retry { r.retry_job } else { None },
                    r.id
                ],
            )?;
        }
        audit(&tx, &r.owner, "schedule_backup", &r.label, status)?;
        tx.commit()?;
        Ok(())
    })
    .await
}
pub async fn worker(db: Db) {
    loop {
        match claim(&db).await {
            Ok(Some(run)) => {
                let mut run = run;
                if run.retry_job.is_some() {
                    run.label += " · 重传原备份"
                }
                let error = match perform(&db, &run).await {
                    Err(e) => Some(e),
                    Ok(file) => {
                        let mut failure = None;
                        if run.offsite {
                            match crate::archives::send(
                                &db,
                                run.engine.clone(),
                                run.name.clone(),
                                file.clone(),
                            )
                            .await
                            {
                                Ok(()) => run.label += " · 异地已校验",
                                Err(e) => {
                                    failure = Some(format!("本地已保存，异地失败 · {}", e.1));
                                    run.keep = 0;
                                    run.retry_job = Some(run.retry_job.unwrap_or(run.job));
                                }
                            }
                        }
                        match retain(&db, &run, file).await {
                            Ok(n) if n > 0 => run.label += &format!(" · 已清理 {n} 份"),
                            Err(e) => {
                                eprintln!("retention: {e:?}");
                                run.label += " · 清理未完成，请检查存储";
                            }
                            _ => {}
                        }
                        failure
                    }
                };
                if let Err(e) = finish(&db, run, error).await {
                    eprintln!("schedule finish: {e:?}")
                }
            }
            Err(e) => eprintln!("schedule claim: {e:?}"),
            Ok(None) => {
                // A new plan or "run now" wakes the scheduler immediately.
                let delay=db.run(|c|Ok(c.query_row("SELECT min(60,max(1,coalesce(min(next_at)-unixepoch(),60))) FROM schedules WHERE enabled=1 AND running=0",[],|r|r.get::<_,u64>(0))?)).await.unwrap_or(5);
                tokio::select! {
                    _=tokio::time::sleep(Duration::from_secs(delay))=>{},
                    _=WAKE.notified()=>{},
                }
                continue;
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(flavor = "current_thread")]
    async fn manual_queue_cancels_only_before_claim() {
        let dir = std::env::temp_dir().join(format!("ag-queue-{}", crate::auth::secret()));
        let db = Db::open(&dir).unwrap();
        let queued=db.run(|c|{
            c.execute_batch("INSERT INTO users(username,password_hash,role) VALUES('owner','x','admin');
                INSERT INTO schedules(engine,name,owner,minutes,retries,next_at,enabled) VALUES('panel','','owner',60,0,123,0);")?;
            let tx=c.transaction()?;
            queue(&tx,1,None)?;
            let first=tx.last_insert_rowid();
            cancel_queued(&tx,1,first)?;
            queue(&tx,1,None)?;
            let second=tx.last_insert_rowid();
            assert!(cancel_queued(&tx,1,first).is_err());
            tx.commit()?;
            Ok(second)
        }).await.unwrap();
        let run = claim(&db).await.unwrap().unwrap();
        assert_eq!(run.job, queued);
        db.run(move |c| {
            let tx = c.transaction()?;
            assert!(cancel_queued(&tx, 1, queued).is_err());
            Ok(())
        })
        .await
        .unwrap();
        finish(&db, run, Some("failed".to_owned())).await.unwrap();
        db.run(move |c| {
            let tx = c.transaction()?;
            queue(&tx, 1, Some(queued))?;
            assert_eq!(
                tx.query_row("SELECT next_at FROM schedules WHERE id=1", [], |r| r
                    .get::<_, i64>(0))?,
                123
            );
            Ok(())
        })
        .await
        .unwrap();
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[tokio::test(flavor = "current_thread")]
    async fn remote_retry_reuses_copy_after_reopen() {
        let dir = std::env::temp_dir().join(format!("ag-retry-{}", crate::auth::secret()));
        let db = Db::open(&dir).unwrap();
        db.run(|c| {
            c.execute_batch(
                "INSERT INTO users(username,password_hash,role) VALUES('owner','x','admin');
            INSERT INTO schedules(engine,name,owner,minutes,retries,next_at,keep_count,offsite)
            VALUES('panel','','owner',60,2,0,2,1);",
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let mut run = claim(&db).await.unwrap().unwrap();
        let file = perform(&db, &run).await.unwrap();
        run.retry_job = Some(run.job);
        run.keep = 0;
        retain(&db, &run, file.clone()).await.unwrap();
        finish(&db, run, Some("upload failure".into()))
            .await
            .unwrap();
        drop(db);
        let db = Db::open(&dir).unwrap();
        crate::jobs::recover(&db).await.unwrap();
        db.run(|c| {
            c.execute("UPDATE schedules SET next_at=0", [])?;
            Ok(())
        })
        .await
        .unwrap();
        let retry = claim(&db).await.unwrap().unwrap();
        assert_eq!(retry.attempt, 1);
        let original = perform(&db, &retry).await.unwrap();
        assert_eq!(original, file);
        retain(&db, &retry, original).await.unwrap();
        finish(&db, retry, None).await.unwrap();
        db.run(|c| {
            assert_eq!(
                c.query_row("SELECT count(*) FROM schedule_copies", [], |r| r
                    .get::<_, i64>(0))?,
                1
            );
            assert!(c.query_row(
                "SELECT retry_job IS NULL AND attempt=0 FROM schedules",
                [],
                |r| r.get::<_, bool>(0)
            )?);
            Ok(())
        })
        .await
        .unwrap();
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn deadlines() {
        assert_eq!(next(60, 5, None, 127, 0), 360);
        assert_eq!(next(60, 5, Some(1), 127, 0), 86460);
        assert_eq!(next(59, 5, Some(1), 127, 0), 60);
        assert_eq!(next(0, 5, Some(120), 1, 480), 4 * 86400 - 21600);
        assert_eq!(next(0, 5, Some(0), 8, 0), 7 * 86400);
        assert_eq!(next(0, 5, Some(1439), 4, -120), 7140);
    }
}

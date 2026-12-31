//! Recover only work that has not started, or that is owned by systemd.
use super::{audit, Db, OptionalExtension, Result};

pub async fn recover(db: &Db) -> Result<()> {
    let update = db
        .run(|c| {
            let tx = c.transaction()?;
            let pending = tx.query_row(
            "SELECT id,owner,detail FROM jobs WHERE kind='panel_update' AND stage='running'",
            [], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))
        ).optional()?;
            // A queue entry and its manual flag are created and claimed together.
            // Snapshot restore clears the flag: never replay an archived queue.
            tx.execute(
                "UPDATE schedules SET manual=0 WHERE manual=1 AND (running=1 OR NOT EXISTS(
             SELECT 1 FROM jobs WHERE kind='schedule_'||schedules.id AND stage='queued'
             AND owner=schedules.owner))",
                [],
            )?;
            let interrupted = {
                let mut stmt = tx.prepare(
                    "UPDATE jobs SET stage='interrupted',finished_at=unixepoch(),
                 detail=CASE WHEN detail='' THEN '' ELSE detail||' · ' END ||
                    CASE WHEN stage='queued' THEN '排队记录已失效，本次未执行'
                         ELSE '面板已重启，执行结果未确认' END
                 WHERE stage IN ('queued','running') AND id IS NOT ?
                 AND NOT (stage='queued' AND EXISTS(
                    SELECT 1 FROM schedules s WHERE jobs.kind='schedule_'||s.id
                    AND s.manual=1 AND s.running=0 AND jobs.owner=s.owner))
                 RETURNING owner,kind,id",
                )?;
                let rows = stmt.query_map([pending.as_ref().map(|u| u.0)], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                })?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            for (owner, kind, id) in interrupted {
                audit(&tx, &owner, &kind, &id.to_string(), "failed")?;
            }
            tx.execute(
                "UPDATE schedules SET running=0,attempt=0,retry_job=NULL WHERE running=1",
                [],
            )?;
            tx.commit()?;
            Ok(pending)
        })
        .await?;
    if let Some((id, owner, version)) = update {
        crate::hosting::resume_update(db.clone(), owner, id, version);
    }
    Ok(())
}

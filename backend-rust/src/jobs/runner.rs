//! Short-lived workers share the existing SQLite slot and audit transaction.
//! Never persist request payloads or credentials. Schedules own their retry transaction.
use super::{audit, params, Db, Error, Result, StatusCode};
use std::future::Future;
use tokio::sync::oneshot;

pub(crate) struct Task {
    pub kind: String,
    pub label: String,
    pub action: String,
    // None uses the assigned job number, with the label if available.
    pub target: Option<String>,
    pub conflict: &'static str,
}

impl Task {
    pub async fn start<F, W>(self, db: Db, owner: String, work: F) -> Result<i64>
    where
        F: FnOnce(i64) -> W + Send + 'static,
        W: Future<Output = std::result::Result<String, String>> + Send + 'static,
    {
        self.start_after(db, owner, None, work).await
    }

    pub(crate) async fn start_after<F, W>(
        self,
        db: Db,
        owner: String,
        previous: Option<i64>,
        work: F,
    ) -> Result<i64>
    where
        F: FnOnce(i64) -> W + Send + 'static,
        W: Future<Output = std::result::Result<String, String>> + Send + 'static,
    {
        // Detach before waiting on SQLite. Dropping the HTTP response must not
        // leave a reserved slot without its worker.
        let (accepted, reply) = oneshot::channel();
        tokio::spawn(async move {
            let kind = self.kind.clone();
            let conflict = self.conflict;
            let user = owner.clone();
            let description = self.label.clone();
            let id = db.run(move |c| {
                if c.execute(
                    "INSERT INTO jobs(kind,owner,stage,detail)
                     SELECT ?1,?2,'running',?3 WHERE ?4 IS NULL OR EXISTS(
                       SELECT 1 FROM jobs WHERE id=?4 AND kind=?1 AND stage IN ('failed','interrupted')
                       AND id=(SELECT MAX(id) FROM jobs WHERE kind=?1)
                     ) ON CONFLICT DO NOTHING",
                    params![kind, user, description,previous],
                )? != 1 {
                    if previous.is_some() {
                        return Err(Error(StatusCode::CONFLICT, "已提交过新的备份，请刷新任务列表"));
                    }
                    return Err(Error(StatusCode::CONFLICT, conflict));
                }
                Ok(c.last_insert_rowid())
            }).await;
            let id = match id {
                Ok(id) => id,
                Err(err) => {
                    let _ = accepted.send(Err(err));
                    return;
                }
            };
            let _ = accepted.send(Ok(id));
            self.run(db, owner, id, work).await;
        });
        reply.await.map_err(Error::internal)?
    }

    pub(crate) async fn run<F, W>(self, db: Db, owner: String, id: i64, work: F)
    where
        F: FnOnce(i64) -> W + Send + 'static,
        W: Future<Output = std::result::Result<String, String>> + Send + 'static,
    {
        let Self {
            label,
            action,
            target,
            ..
        } = self;
        let target = target.unwrap_or_else(|| {
            if label.is_empty() {
                id.to_string()
            } else {
                format!("{label} · #{id}")
            }
        });
        let result = tokio::spawn(async move { work(id).await })
            .await
            .unwrap_or_else(|_| Err("任务异常中止，请核对实际状态".into()));
        let (stage, status, message) = match result {
            Ok(message) => ("done", "success", message),
            Err(message) => ("failed", "failed", message),
        };
        let detail = if label.is_empty() {
            message
        } else {
            format!("{label} · {message}")
        };
        // Only retry the final transaction, never re-run the operation.
        let result = std::sync::Arc::new((owner, action, target, detail));
        for attempt in 0..3 {
            let fields = result.clone();
            let saved = db
                .run(move |c| {
                    let (owner, action, target, detail) = &*fields;
                    let tx = c.transaction()?;
                    if tx.execute(
                        "UPDATE jobs SET stage=?,detail=?,finished_at=unixepoch()
                 WHERE id=? AND stage='running'",
                        params![stage, detail, id],
                    )? == 1
                    {
                        audit(&tx, owner, action, target, status)?;
                    }
                    tx.commit()?;
                    Ok(())
                })
                .await;
            match saved {
                Ok(()) => return,
                Err(err) if attempt == 2 => eprintln!("job {id}: {err:?}"),
                Err(_) => {
                    tokio::time::sleep(std::time::Duration::from_millis(250 << attempt)).await
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn example() -> Task {
        Task {
            kind: "example".into(),
            label: "example".into(),
            action: "test_action".into(),
            target: None,
            conflict: "busy",
        }
    }

    #[tokio::test]
    async fn disconnect_conflict_and_worker_failure() {
        let path = std::env::temp_dir().join(format!("ag-job-{}", crate::auth::secret()));
        let db = Db::open(&path).unwrap();
        let (release, hold) = oneshot::channel();
        let (running, started) = oneshot::channel();
        let request =
            tokio::spawn(
                example().start(db.clone(), "tester".into(), move |id| async move {
                    running.send(id).unwrap();
                    hold.await.unwrap();
                    Ok("finished".into())
                }),
            );
        let id = started.await.unwrap();
        request.abort();
        assert_eq!(
            example()
                .start(db.clone(), "other".into(), |_| async {
                    panic!("duplicate task must never run")
                })
                .await
                .unwrap_err()
                .0,
            StatusCode::CONFLICT
        );
        release.send(()).unwrap();
        assert_eq!(completed(&db, id).await, ("done".into(), "success".into()));
        let next = example()
            .start(db.clone(), "tester".into(), |_| async {
                panic!("simulate worker failure")
            })
            .await
            .unwrap();
        assert_eq!(
            completed(&db, next).await,
            ("failed".into(), "failed".into())
        );
        drop(db);
        std::fs::remove_dir_all(path).unwrap();
    }

    async fn completed(db: &Db, id: i64) -> (String, String) {
        use rusqlite::OptionalExtension;
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let result = db
                    .run(move |c| {
                        Ok(c.query_row(
                            "SELECT j.stage,a.status FROM jobs j JOIN audit a ON a.username=j.owner
                     AND a.action='test_action' AND a.target='example · #'||j.id
                     WHERE j.id=? AND j.finished_at IS NOT NULL",
                            [id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?)
                    })
                    .await
                    .unwrap();
                if let Some(done) = result {
                    return done;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap()
    }
}

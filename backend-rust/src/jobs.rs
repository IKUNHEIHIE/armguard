use crate::{
    auth::{secret, User},
    db::{audit, Db},
    error::{ok, Api, Error, Result},
};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Extension,
};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{fs, path::Path as FsPath};

pub(crate) const CANCELLED: &str = "已取消本次手动备份，原排期不变";

mod recovery;
pub use recovery::recover;

pub(crate) fn snapshot(root: &FsPath, id: i64) -> Result<String> {
    let target = root.join("backups");
    fs::create_dir_all(&target)?;
    let name = format!("panel-{id}-{}.sqlite3", secret());
    let tmp = target.join(format!(".{name}.tmp"));
    let copy = || -> Result<()> {
        let src = Connection::open_with_flags(
            root.join("panel.sqlite3"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        src.backup(rusqlite::DatabaseName::Main, &tmp, None)?;
        let out = Connection::open(&tmp)?;
        out.execute_batch("PRAGMA secure_delete=ON; DELETE FROM sessions; DELETE FROM factors WHERE pending_session IS NOT NULL;")?;
        out.execute("DELETE FROM deliveries", [])?;
        if out.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? != "ok" {
            return Err(Error::internal("backup integrity check failed"));
        }
        drop(out);
        fs::File::open(&tmp)?.sync_all()?;
        fs::rename(&tmp, target.join(&name))?;
        fs::File::open(&target)?.sync_all()?;
        Ok(())
    };
    if let Err(e) = copy() {
        let _ = fs::remove_file(tmp);
        return Err(e);
    }
    Ok(name)
}

mod runner;
pub(crate) use runner::Task;

pub async fn backup(State(db): State<Db>, Extension(user): Extension<User>) -> Api {
    user.admin()?;
    panel_backup(db, user.name, None).await
}

async fn panel_backup(db: Db, owner: String, previous: Option<i64>) -> Api {
    let root = db.root.clone();
    let id = Task {
        kind: "panel_backup".into(),
        label: String::new(),
        action: "panel_backup".into(),
        target: None,
        conflict: "已有备份任务正在运行",
    }
    .start_after(db, owner, previous, move |id| async move {
        tokio::task::spawn_blocking(move || snapshot(&root, id))
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| "备份失败，请检查目录权限和磁盘空间".to_owned())
    })
    .await?;
    ok(json!({"task_id":id}))
}

// The first field of a site backup is its validated domain. Never replay
// request bodies or infer a restore operation from the task description.
fn site_target(detail: &str) -> Option<&str> {
    let (domain, _) = detail.split_once(" · ")?;
    crate::hosting_protocol::domain_valid(domain).then_some(domain)
}

pub async fn retry(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Path(id): Path<i64>,
) -> Api {
    user.admin()?;
    let (kind, detail) = db
        .run(move |c| {
            c.query_row(
                "SELECT kind,detail FROM jobs WHERE id=? AND stage IN ('failed','interrupted')",
                [id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
            .ok_or(Error(
                StatusCode::CONFLICT,
                "任务不存在或状态已变更，请刷新",
            ))
        })
        .await?;
    match kind.as_str() {
        "panel_backup" => panel_backup(db, user.name, Some(id)).await,
        "site_backup" => {
            let domain = site_target(&detail).ok_or(Error::invalid("请从网站页面重新备份"))?;
            crate::hosting::start_site_backup(db, user.name, domain.to_owned(), Some(id)).await
        }
        _ => Err(Error::invalid(
            "该任务不支持直接重试，请核对状态后到原页面操作",
        )),
    }
}

fn job(row: &rusqlite::Row) -> rusqlite::Result<Value> {
    let kind = row.get::<_, String>(1)?;
    let stage = row.get::<_, String>(2)?;
    let detail = row.get::<_, String>(5)?;
    let status = if stage == "interrupted" && detail == CANCELLED {
        "cancelled"
    } else {
        stage.as_str()
    };
    let retryable = status != "cancelled"
        && row.get::<_, bool>(6)?
        && (kind != "site_backup" || site_target(&detail).is_some());
    Ok(json!({"task_id":row.get::<_,i64>(0)?,"kind":kind,
    "stage":status,"created_at":row.get::<_,i64>(3)?,
    "finished_at":row.get::<_,Option<i64>>(4)?,"detail":detail,"retryable":retryable}))
}
const SELECT: &str = "SELECT id,kind,stage,created_at,finished_at,detail,
    CASE WHEN stage NOT IN ('failed','interrupted') THEN 0
    WHEN kind IN ('panel_backup','site_backup') THEN id=(SELECT MAX(j.id) FROM jobs j WHERE j.kind=jobs.kind)
    ELSE EXISTS(
      SELECT 1 FROM schedules s WHERE s.id=CAST(substr(jobs.kind,10) AS INTEGER)
       AND jobs.kind='schedule_'||s.id AND s.attempt=0 AND s.running=0 AND s.manual=0
       AND (s.enabled=0 OR s.next_at>unixepoch())
       AND jobs.id=(SELECT MAX(j.id) FROM jobs j WHERE j.kind=jobs.kind)
    ) END FROM jobs";
pub async fn list(State(db): State<Db>, Extension(user): Extension<User>) -> Api {
    user.admin()?;
    let list = db
        .run(|c| {
            let mut stmt = c.prepare(&format!(
                "{SELECT} ORDER BY stage IN ('running','queued') DESC,id DESC LIMIT 50"
            ))?;
            let rows = stmt
                .query_map([], job)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await?;
    ok(json!({"list":list}))
}
pub async fn get(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Path(id): Path<i64>,
) -> Api {
    user.admin()?;
    ok(db
        .run(move |c| {
            c.query_row(&format!("{SELECT} WHERE id=?"), [id], job)
                .optional()?
                .ok_or(Error(StatusCode::NOT_FOUND, "任务不存在"))
        })
        .await?)
}
#[derive(Deserialize)]
pub struct Page {
    page: Option<u32>,
    page_size: Option<u32>,
    action: Option<String>,
    status: Option<String>,
    search: Option<String>,
    ascending: Option<bool>,
}
pub async fn logs(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Query(q): Query<Page>,
) -> Api {
    user.admin()?;
    let size = q.page_size.unwrap_or(20).clamp(1, 100);
    let page = q.page.unwrap_or(1).max(1);
    let offset = i64::from(page - 1) * i64::from(size);
    let action = q.action.unwrap_or_default();
    let status = q.status.unwrap_or_default();
    let search = q.search.unwrap_or_default().trim().to_owned();
    if search.chars().count() > 100
        || !matches!(status.as_str(), "" | "success" | "failed" | "blocked")
    {
        return Err(Error::invalid("请检查关键字长度和状态筛选"));
    }
    let order = if q.ascending.unwrap_or(false) {
        "ASC"
    } else {
        "DESC"
    };
    ok(db.run(move|c|{
        const FILTER:&str="FROM audit WHERE (?1='' OR action=?1) AND (?2='' OR status=?2)
            AND (?3='' OR instr(lower(username),lower(?3))>0 OR instr(lower(action),lower(?3))>0 OR instr(lower(target),lower(?3))>0)";
        let total:i64=c.query_row(&format!("SELECT count(*) {FILTER}"),params![action,status,search],|r|r.get(0))?;
        let mut stmt=c.prepare(&format!("SELECT id,username,action,target,status,strftime('%Y-%m-%dT%H:%M:%SZ',created_at,'unixepoch')
            {FILTER} ORDER BY id {order} LIMIT ?4 OFFSET ?5"))?;
        let list=stmt.query_map(params![action,status,search,size,offset],|r|Ok(json!({
            "id":r.get::<_,i64>(0)?,"username":r.get::<_,String>(1)?,"action":r.get::<_,String>(2)?,
            "target":r.get::<_,String>(3)?,"status":r.get::<_,String>(4)?,"created_at":r.get::<_,String>(5)?
        })))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(json!({"list":list,"total":total,"page":page,"page_size":size}))
    }).await?)
}

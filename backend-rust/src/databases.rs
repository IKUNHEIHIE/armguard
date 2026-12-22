//! Panel-managed SQLite files only. Identity is the exact database name.
use crate::{
    auth::{secret, User},
    db::{audit, Db},
    error::{ok, Api, Error, Result},
};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    Extension, Json,
};
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use serde_json::json;
use std::{fs, os::unix::fs::OpenOptionsExt, path::Path as FsPath};

#[derive(Deserialize)]
pub struct Create {
    db_name: String,
}

pub fn valid_name(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
fn validate(name: &str) -> Result<()> {
    if !valid_name(name) {
        return Err(Error::invalid(
            "名称只允许 1 到 48 个英文字母、数字、下划线或短横线",
        ));
    }
    Ok(())
}
fn verify(path: &FsPath) -> Result<Connection> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(Error::invalid("数据库文件不可用"));
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.execute_batch("PRAGMA trusted_schema=OFF;")?;
    if conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? != "ok" {
        return Err(Error::internal("SQLite integrity check failed"));
    }
    Ok(conn)
}
pub(crate) fn direct(root: &FsPath, name: &str, action: &str, payload: &[u8]) -> Result<Vec<u8>> {
    use std::io::Write;
    validate(name)?;
    let dir = root.join("databases");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{name}.db"));
    let temp = dir.join(secret());
    let operate = || -> Result<Vec<u8>> {
        if action == "delete" {
            if payload != name.as_bytes() {
                return Err(Error::invalid("请确认库名"));
            }
            let source = fs::File::open(&path)?;
            rustix::fs::flock(
                &source,
                rustix::fs::FlockOperation::NonBlockingLockExclusive,
            )
            .map_err(|_| Error(StatusCode::CONFLICT, "正在操作该库"))?;
            let backups = dir.join("backups").join(name);
            fs::create_dir_all(&backups)?;
            verify(&path)?.backup(rusqlite::DatabaseName::Main, &temp, None)?;
            verify(&temp)?;
            fs::rename(&temp, backups.join(format!("{}.db", secret())))?;
            fs::remove_file(path)?;
            return Ok(vec![]);
        }
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        if action == "upload" {
            if !payload.starts_with(b"SQLite format 3\0") {
                return Err(Error::invalid("请选择完整的 SQLite 数据库文件"));
            }
            out.write_all(payload)?;
            out.sync_all()?;
            verify(&temp)
                .map_err(|_| Error::invalid("数据库校验失败，请导入完整的 SQLite 快照"))?;
            fs::hard_link(&temp, path).map_err(|e| match e.kind() {
                std::io::ErrorKind::AlreadyExists => Error(StatusCode::CONFLICT, "数据库已存在"),
                _ => e.into(),
            })?;
            return Ok(vec![]);
        }
        let too_large = Error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "超过 16 MiB，请使用服务器备份",
        );
        if fs::metadata(&path)?.len() > crate::operations::MAX_DATA as u64 {
            return Err(too_large);
        }
        verify(&path)?.backup(rusqlite::DatabaseName::Main, &temp, None)?;
        if fs::metadata(&temp)?.len() > crate::operations::MAX_DATA as u64 {
            return Err(too_large);
        }
        Ok(fs::read(&temp)?)
    };
    let result = operate();
    let _ = fs::remove_file(temp);
    result
}
fn local_versions(dir: &FsPath, name: &str) -> Result<Vec<serde_json::Value>> {
    let copies = dir.join("backups").join(name);
    let mut backups = vec![];
    if copies.is_dir() {
        for entry in fs::read_dir(copies)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "db") || !entry.file_type()?.is_file() {
                continue;
            }
            let Some(key) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| valid_key(s))
            else {
                continue;
            };
            let meta = entry.metadata()?;
            let created = meta
                .modified()?
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            backups.push(json!({"id":key,"size":meta.len(),"created_at":created}));
        }
    }
    backups.sort_by_key(|v| std::cmp::Reverse(v["created_at"].as_u64()));
    Ok(backups)
}
pub async fn list(State(db): State<Db>, Extension(user): Extension<User>) -> Api {
    user.admin()?;
    let root = db.root.clone();
    let (list,archived)=tokio::task::spawn_blocking(move||->Result<_>{
        let dir=root.join("databases");
        fs::create_dir_all(&dir)?;
        let mut list=vec![];
        for item in fs::read_dir(&dir)?{
            let item=item?;
            if !item.file_type()?.is_file(){continue;}
            let file=item.file_name();
            let Some(name)=file.to_str().and_then(|s|s.strip_suffix(".db")).filter(|n|valid_name(n)) else {continue;};
            let backups=local_versions(&dir,name)?;
            list.push(json!({"db_name":name,"type":"sqlite","size_bytes":item.metadata()?.len(),"backup_count":backups.len(),"backups":backups}));
        }
        let mut archived=vec![];
        let root=dir.join("backups");
        if root.is_dir(){
            for entry in fs::read_dir(root)?{
                let entry=entry?;
                if !entry.file_type()?.is_dir(){continue}
                let Some(name)=entry.file_name().to_str().filter(|n|valid_name(n)).map(str::to_owned) else{continue};
                if dir.join(format!("{name}.db")).try_exists()?{continue}
                let backups=local_versions(&dir,&name)?;
                if !backups.is_empty(){archived.push(json!({"name":name,"backups":backups}))}
            }
        }
        Ok((list,archived))
    }).await.map_err(Error::internal)??;
    ok(json!({"list":list,"archived":archived}))
}

pub async fn create(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Json(data): Json<Create>,
) -> Api {
    user.admin()?;
    let name = data.db_name;
    validate(&name)?;
    let root = db.root.clone();
    let path = root.join("databases").join(format!("{name}.db"));
    let result = tokio::task::spawn_blocking(move || -> Result<()> {
        let dir = root.join("databases");
        fs::create_dir_all(&dir)?;
        let temp = dir.join(secret());
        let init = || -> Result<()> {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temp)?;
            Connection::open(&temp)?.execute_batch("VACUUM")?;
            verify(&temp)?;
            fs::hard_link(&temp, &path).map_err(|e| match e.kind() {
                std::io::ErrorKind::AlreadyExists => Error(StatusCode::CONFLICT, "数据库已存在"),
                _ => e.into(),
            })?;
            Ok(())
        };
        let outcome = init();
        let _ = fs::remove_file(temp);
        outcome
    })
    .await
    .map_err(Error::internal)?;
    let status = if result.is_ok() { "success" } else { "failed" };
    db.run(move |c| audit(c, &user.name, "database_create", &name, status))
        .await?;
    result?;
    ok(json!(null))
}
pub async fn backup(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Path(name): Path<String>,
) -> Api {
    user.admin()?;
    backup_named(db, user.name, name).await
}
pub(crate) async fn backup_named(db: Db, owner: String, name: String) -> Api {
    validate(&name)?;
    let src = db.root.join("databases").join(format!("{name}.db"));
    let dir = db.root.join("databases/backups").join(&name);
    let result = tokio::task::spawn_blocking(move || -> Result<String> {
        if !src.try_exists()? {
            return Err(Error(StatusCode::NOT_FOUND, "数据库不存在"));
        }
        let conn = verify(&src)?;
        fs::create_dir_all(&dir)?;
        let key = secret();
        let tmp = dir.join(format!("{key}.tmp"));
        let file = format!("{key}.db");
        let copy = || -> Result<()> {
            conn.backup(rusqlite::DatabaseName::Main, &tmp, None)?;
            verify(&tmp)?;
            fs::rename(&tmp, dir.join(&file))?;
            Ok(())
        };
        if let Err(e) = copy() {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        Ok(file)
    })
    .await
    .map_err(Error::internal)?;
    let status = if result.is_ok() { "success" } else { "failed" };
    db.run(move |c| audit(c, &owner, "database_backup", &name, status))
        .await?;
    ok(json!({"file_name":result?}))
}

fn valid_key(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Deserialize)]
pub struct Restore {
    id: String,
    target: String,
}

pub async fn restore(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Path(name): Path<String>,
    Json(input): Json<Restore>,
) -> Api {
    user.admin()?;
    validate(&name)?;
    validate(&input.target)?;
    if !valid_key(&input.id) {
        return Err(Error::invalid("无效的备份标识"));
    }
    let label = format!("{} → {}", name, input.target);
    let root = db.root.clone();
    let result = tokio::task::spawn_blocking(move || -> Result<()> {
        let base = root.join("databases");
        let source = base
            .join("backups")
            .join(name)
            .join(format!("{}.db", input.id));
        let target = base.join(format!("{}.db", input.target));
        if !source.try_exists()? {
            return Err(Error(StatusCode::NOT_FOUND, "备份不存在"));
        }
        let conn = verify(&source)?;
        let tmp = base.join(secret());
        let install = || -> Result<()> {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)?;
            conn.backup(rusqlite::DatabaseName::Main, &tmp, None)?;
            verify(&tmp)?;
            fs::hard_link(&tmp, &target).map_err(|e| match e.kind() {
                std::io::ErrorKind::AlreadyExists => {
                    Error(StatusCode::CONFLICT, "目标数据库已存在")
                }
                _ => e.into(),
            })?;
            Ok(())
        };
        let result = install();
        let _ = fs::remove_file(tmp);
        result
    })
    .await
    .map_err(Error::internal)?;
    let status = if result.is_ok() { "success" } else { "failed" };
    db.run(move |c| audit(c, &user.name, "database_restore", &label, status))
        .await?;
    result?;
    ok(json!(null))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transfer {
    action: String,
    path: String,
}
pub async fn transfer(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Path(name): Path<String>,
    Json(req): Json<Transfer>,
) -> Api {
    user.admin()?;
    validate(&name)?;
    let importing = match req.action.as_str() {
        "import" => true,
        "export" => false,
        _ => return Err(Error::invalid("请选择导入或导出")),
    };
    let label = format!("{} · {}", name, req.path);
    let result = crate::files::workspace(&db, move |root| {
        let dir = root.join("databases");
        fs::create_dir_all(&dir)?;
        let managed = dir.join(format!("{name}.db"));
        let workspace = crate::files::resolve(root, &req.path, !importing)?;
        let (source, dest) = if importing {
            (workspace, managed)
        } else {
            (managed, workspace)
        };
        if dest.try_exists()? {
            return Err(Error(StatusCode::CONFLICT, "目标已存在，请使用新名称"));
        }
        let meta = fs::symlink_metadata(&source)
            .map_err(|_| Error(StatusCode::NOT_FOUND, "找不到源文件"))?;
        if !meta.is_file() || meta.len() < 100 || meta.len() > 64 * 1024 * 1024 {
            return Err(Error::invalid("请选择完整的 SQLite 文件，最大 64 MiB"));
        }
        let tmp = dir.join(secret());
        let copy = || -> Result<u64> {
            // Never open a user-provided database alongside untrusted WAL/journal siblings.
            if importing {
                fs::copy(&source, &tmp)?;
                verify(&tmp)
                    .map_err(|_| Error::invalid("SQLite 文件未通过检查，请先导出独立快照"))?;
            } else {
                verify(&source)?.backup(rusqlite::DatabaseName::Main, &tmp, None)?;
                verify(&tmp)?;
            }
            fs::File::open(&tmp)?.sync_all()?;
            let size = fs::metadata(&tmp)?.len();
            fs::hard_link(&tmp, &dest).map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    Error(StatusCode::CONFLICT, "目标已存在")
                } else {
                    e.into()
                }
            })?;
            Ok(size)
        };
        let result = copy();
        let _ = fs::remove_file(&tmp);
        result
    })
    .await;
    let status = if result.is_ok() { "success" } else { "failed" };
    db.run(move |c| {
        audit(
            c,
            &user.name,
            if importing {
                "sqlite_import"
            } else {
                "sqlite_export"
            },
            &label,
            status,
        )
    })
    .await?;
    ok(json!({"size":result?}))
}

#[path = "sqlite_grid.rs"]
mod grid;
#[derive(Deserialize)]
pub struct Query {
    sql: Option<String>,
    edit: Option<grid::Edit>,
}
pub async fn query(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Path(name): Path<String>,
    Json(input): Json<Query>,
) -> Api {
    user.admin()?;
    validate(&name)?;
    let file = db.root.join("databases").join(format!("{name}.db"));
    let run = input.sql.is_some() || input.edit.is_some();
    let action = if input.edit.is_some() {
        "sqlite_edit"
    } else {
        "sqlite_query"
    };
    let data=tokio::task::spawn_blocking(move||->Result<serde_json::Value>{
        use rusqlite::types::ValueRef;
        if let Some(edit)=input.edit{return grid::apply(&file,edit)}
        if !fs::symlink_metadata(&file)?.is_file(){return Err(Error::invalid("数据库文件不可用"))}
        // Integrity checks run on import/backup. Avoid a full database scan per SELECT.
        let conn=Connection::open_with_flags(&file,OpenFlags::SQLITE_OPEN_READ_ONLY|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        conn.execute_batch("PRAGMA trusted_schema=OFF;")?;
        let tables=conn.prepare("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name LIMIT 500")?
            .query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let Some(sql)=input.sql else{return Ok(json!({"tables":tables}))};
        let (table,stmt)=crate::select::compile(&sql,false,false).ok_or(Error::invalid("仅支持单表 SELECT，最多 100 行"))?;
        if !tables.contains(&table){return Err(Error::invalid("请选择当前库中的表"))}
        let mut statement=conn.prepare(&stmt).map_err(|_|Error::invalid("请检查字段"))?;
        let count=statement.column_count();
        let columns=statement.column_names().into_iter().map(str::to_owned).collect::<Vec<_>>();
        let key=grid::key(&conn,&table)?.filter(|k|columns.contains(k));
        let mut records=Vec::new();
        let mut out=columns.join("\t");
        if out.len()>65536{return Err(Error::invalid("结果超过 64 KiB，请减少字段或行数"))}
        let mut rows=statement.query([])?;
        while let Some(row)=rows.next()?{
            let mut cells=Vec::with_capacity(count);
            out.push('\n');
            for i in 0..count{
                if i!=0{out.push('\t')}
                let (kind,v)=match row.get_ref(i)?{
                    ValueRef::Null=>("null","NULL".to_owned()),
                    ValueRef::Integer(n)=>("integer",n.to_string()),
                    ValueRef::Real(n)=>("readonly",n.to_string()),
                    ValueRef::Text(t)=>{
                        if t.len()>65536{return Err(Error::invalid("结果超过 64 KiB，请减少字段或行数"))}
                        let text=String::from_utf8_lossy(t);
                        (if matches!(text,std::borrow::Cow::Borrowed(_)){"text"}else{"readonly"},text.into_owned())
                    }
                    ValueRef::Blob(b)=>("readonly",format!("[{} bytes]",b.len())),
                };
                out.push_str(&v);
                cells.push(serde_json::Value::Array(vec![kind.into(),v.into()]));
                if out.len()>65536{return Err(Error::invalid("结果超过 64 KiB，请减少字段或行数"))}
            }
            records.push(cells);
        }
        Ok(json!({"output":out,"columns":columns,"records":records,"key":key,"table":table}))
    }).await.map_err(Error::internal)?;
    if run {
        let status = if data.is_ok() { "success" } else { "failed" };
        db.run(move |c| audit(c, &user.name, action, &name, status))
            .await?;
    }
    ok(data?)
}

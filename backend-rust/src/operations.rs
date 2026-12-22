//! The web process never opens docker.sock or receives engine administrator credentials.
use crate::{
    auth::User,
    db::{audit, Db},
    error::{Error, Result},
    ops_protocol::{Reply, Request},
};
use axum::{
    extract::State,
    http::StatusCode as S,
    response::{IntoResponse, Response},
    Extension, Json,
};
use rusqlite::params;
use serde_json::json;
use std::{
    io::{Read, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    time::Duration,
};

const OFFLINE: Error = Error(
    S::SERVICE_UNAVAILABLE,
    "请在「服务 → 初始化」中启用 Docker 和所需数据库",
);
pub(crate) async fn invoke(req: Request) -> Result<Reply> {
    tokio::task::spawn_blocking(move || {
        let socket = std::env::var_os("ARMGUARD_OPS_SOCKET").ok_or(OFFLINE)?;
        let mut stream = UnixStream::connect(socket).map_err(|_| OFFLINE)?;
        stream.set_read_timeout(Some(Duration::from_secs(265)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        stream.write_all(&serde_json::to_vec(&req).map_err(Error::internal)?)?;
        stream.shutdown(Shutdown::Write)?;
        let mut bytes = vec![];
        stream
            .take(2 * 1024 * 1024)
            .read_to_end(&mut bytes)
            .map_err(|_| OFFLINE)?;
        serde_json::from_slice(&bytes).map_err(|_| OFFLINE)
    })
    .await
    .map_err(Error::internal)?
}

fn respond(r: Reply) -> Response {
    let status = if r.code == 0 {
        S::OK
    } else {
        S::from_u16(r.code).unwrap_or(S::BAD_GATEWAY)
    };
    (status, Json(r)).into_response()
}

async fn submit(db: Db, owner: String, req: Request) -> Result<Response> {
    let tag = format!("{}_{}", req.engine, req.action);
    let target = match req.engine.as_str() {
        "image" => req.image.clone(),
        "docker" if req.action != "create" => req.id.clone(),
        _ => req.name.clone(),
    }
    .unwrap_or_default();
    let target = if let Some(dest) = &req.target {
        format!("{target} → {dest}")
    } else {
        target
    };
    if (req.engine == "compose" && matches!(req.action.as_str(), "create" | "update"))
        || matches!(
            req.action.as_str(),
            "pull"
                | "backup"
                | "restore"
                | "clone"
                | "migrate"
                | "ship"
                | "install"
                | "upgrade"
                | "rollback"
        )
    {
        let kind = tag.clone();
        let label = format!("{} · {}", req.engine, target);
        let description = label.clone();
        let user = owner.clone();
        let id=db.run(move|c|{
            let changed=c.execute("INSERT INTO jobs(kind,owner,stage,detail) VALUES(?,?,'running',?) ON CONFLICT DO NOTHING",params![kind,user,description])?;
            if changed==0{return Err(Error(S::CONFLICT,"同类任务正在运行"))}
            Ok(c.last_insert_rowid())
        }).await?;
        tokio::spawn(async move {
            let done = match req.action.as_str() {
                "restore" if req.engine == "stack" => "已恢复到新项目",
                "migrate" => "已校验异地副本并迁入新库",
                "ship" => "已上传加密副本并通过回读校验",
                "clone" => "已复制到新库",
                "upgrade" => "已更新 Web 镜像",
                "rollback" => "已回退 Web 镜像",
                "install" => "应用已安装",
                "pull" => "镜像已拉取",
                "create" | "update" => "Compose 项目已部署",
                "restore" => "已恢复到新库",
                _ => "备份已完成",
            };
            let (stage, status, msg) = match invoke(req).await {
                Ok(r) if r.code == 0 => ("done", "success", done.to_string()),
                Ok(r) => ("failed", "failed", r.message),
                Err(e) => ("failed", "failed", e.1.to_owned()),
            };
            if let Err(e) = db
                .run(move |c| {
                    let tx = c.transaction()?;
                    tx.execute(
                        "UPDATE jobs SET stage=?,detail=?,finished_at=unixepoch() WHERE id=?",
                        params![stage, format!("{label} · {msg}"), id],
                    )?;
                    audit(&tx, &owner, &tag, &target, status)?;
                    tx.commit()?;
                    Ok(())
                })
                .await
            {
                eprintln!("operation {id}: {e:?}")
            }
        });
        return Ok(Json(json!({"code":0,"message":"ok","data":{"task_id":id}})).into_response());
    }
    let r = invoke(req).await;
    let status = if r.as_ref().is_ok_and(|v| v.code == 0) {
        "success"
    } else {
        "failed"
    };
    db.run(move |c| audit(c, &owner, &tag, &target, status))
        .await?;
    Ok(respond(r?))
}
pub(crate) const MAX_DATA: usize = 16 * 1024 * 1024;
fn file_response(data: Vec<u8>) -> Response {
    (
        [
            ("content-type", "application/octet-stream"),
            ("cache-control", "no-store"),
        ],
        data,
    )
        .into_response()
}

pub async fn limit_transfer(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Result<Response> {
    // Limit buffering before Bytes extraction on small hosts.
    static TRANSFER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let _permit = TRANSFER
        .try_acquire()
        .map_err(|_| Error(S::CONFLICT, "另一项数据库传输正在进行，请稍后重试"))?;
    Ok(next.run(req).await)
}

pub async fn transfer(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    axum::extract::Path((engine, name, action)): axum::extract::Path<(String, String, String)>,
    body: axum::body::Bytes,
) -> Result<Response> {
    user.admin()?;
    let sqlite = engine == "sqlite";
    let allowed = match action.as_str() {
        "delete" => sqlite && body.as_ref() == name.as_bytes(),
        "upload" => !body.is_empty() && body.len() <= MAX_DATA,
        "download" => body.is_empty(),
        _ => false,
    };
    if !allowed
        || if sqlite {
            !crate::databases::valid_name(&name)
        } else {
            !matches!(engine.as_str(), "mysql" | "postgres")
                || !crate::ops_protocol::name_valid(&name)
        }
    {
        return Err(Error::invalid("请检查库名、文件大小和操作类型"));
    }
    let root = db.root.clone();
    let tag = format!("{engine}_{action}");
    let target = name.clone();
    let result = tokio::task::spawn_blocking(move || -> Result<Response> {
        use std::io::{BufRead, BufReader};
        let download = action == "download";
        if sqlite {
            let bytes = crate::databases::direct(&root, &name, &action, &body)?;
            return Ok(if download {
                file_response(bytes)
            } else {
                Json(json!({"code":0,"message":"ok","data":null})).into_response()
            });
        }
        let req = Request {
            engine,
            action,
            name: Some(name),
            ..Default::default()
        };
        let mut stream =
            UnixStream::connect(std::env::var_os("ARMGUARD_OPS_SOCKET").ok_or(OFFLINE)?)
                .map_err(|_| OFFLINE)?;
        stream.set_read_timeout(Some(Duration::from_secs(265)))?;
        stream.set_write_timeout(Some(Duration::from_secs(30)))?;
        // The control line stays small. Binary dumps never go through JSON.
        stream.write_all(&serde_json::to_vec(&req).map_err(Error::internal)?)?;
        stream.write_all(b"\n")?;
        stream.write_all(&body)?;
        stream.shutdown(Shutdown::Write)?;
        let mut reader = BufReader::new(stream);
        let mut line = vec![];
        (&mut reader).take(65536).read_until(b'\n', &mut line)?;
        let reply: Reply = serde_json::from_slice(&line).map_err(|_| OFFLINE)?;
        if reply.code != 0 || !download {
            return Ok(respond(reply));
        }
        let mut data = vec![];
        reader.take((MAX_DATA + 1) as u64).read_to_end(&mut data)?;
        if data.is_empty()
            || data.len() > MAX_DATA
            || reply.data["size"].as_u64() != Some(data.len() as u64)
        {
            return Err(Error(S::BAD_GATEWAY, "文件传输不完整"));
        }
        Ok(file_response(data))
    })
    .await
    .map_err(Error::internal)?;
    let status = if result.as_ref().is_ok_and(|r| r.status().is_success()) {
        "success"
    } else {
        "failed"
    };
    db.run(move |c| audit(c, &user.name, &tag, &target, status))
        .await?;
    result
}

pub async fn operate(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Json(req): Json<Request>,
) -> Result<Response> {
    user.admin()?;
    if matches!(
        req.action.as_str(),
        "prune" | "export" | "import" | "download" | "upload"
    ) {
        return Err(Error(S::FORBIDDEN, "仅允许内部备份操作"));
    }
    if !req.valid() {
        return Err(Error::invalid("无效的资源名、标识或操作"));
    }
    if matches!(req.action.as_str(), "list" | "tables" | "stats") {
        return Ok(respond(invoke(req).await?));
    }
    tokio::spawn(submit(db, user.name, req))
        .await
        .map_err(Error::internal)?
}

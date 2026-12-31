//! The unprivileged HTTP server can only submit typed operations to the local broker.
use crate::{
    auth::User,
    db::{audit, Db},
    error::{ok, Api, Error, Result},
    hosting_protocol::{Reply, Request},
};
use axum::{extract::State, http::StatusCode as S, Extension, Json};
use rusqlite::params;
use serde_json::json;
use std::{
    io::{Read, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    time::Duration,
};

const OFFLINE: Error = Error(S::SERVICE_UNAVAILABLE, "请先在应用商店安装并启动 Nginx");
fn call(req: Request) -> Result<Reply> {
    if req.action == "issue" {
        let check = send(
            "ARMGUARD_ADMIN_SOCKET",
            &json!({"op":"xray","name":"prepare443","target":req.domain,"revision":req.revision}),
            90,
        )?;
        if check.code != 0 {
            return Ok(check);
        }
    }
    send(
        "ARMGUARD_WEB_SOCKET",
        &req,
        if req.certificate_job() { 305 } else { 25 },
    )
}
fn send(endpoint: &str, req: &impl serde::Serialize, timeout: u64) -> Result<Reply> {
    let socket = std::env::var_os(endpoint).ok_or(OFFLINE)?;
    let mut stream = UnixStream::connect(socket).map_err(|_| OFFLINE)?;
    stream.set_read_timeout(Some(Duration::from_secs(timeout)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(&serde_json::to_vec(&req).map_err(Error::internal)?)?;
    stream.shutdown(Shutdown::Write)?;
    let mut bytes = Vec::new();
    stream
        .take(8 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|_| OFFLINE)?;
    serde_json::from_slice(&bytes).map_err(|_| OFFLINE)
}

async fn execute(req: Request) -> Result<Reply> {
    tokio::task::spawn_blocking(move || call(req))
        .await
        .map_err(Error::internal)?
}

fn response(reply: Reply) -> Api {
    if reply.code == 0 {
        return ok(reply.data);
    }
    // Only explicit, non-sensitive broker messages are forwarded.
    let status = S::from_u16(reply.code).unwrap_or(S::BAD_GATEWAY);
    use crate::hosting_protocol::website_firewall as fw;
    if let Some(reason) = [fw::HTTP, fw::HTTPS, fw::FULL, fw::FAILED]
        .into_iter()
        .find(|reason| *reason == reply.message)
    {
        return Err(Error(status, reason));
    }
    let reason = match reply.code {
        422 => "请检查自定义指令和路径规则，不能重复、循环或使用未支持的指令",
        503 => OFFLINE.1,
        400 if reply.message.starts_with("根目录") => "请检查 /www/wwwroot 下的目录、首页和访问权限，不支持链接",
        413 => "压缩包超出范围，最多 1 GiB、10000 项、32 层",
        400 if reply.message.starts_with("站点备份")=>"请检查网站目录，备份不支持符号链接和特殊文件",
        409 if reply.message.starts_with("根目录") => "根目录已存在，请选择「使用已有目录」或修改目录名。",
        400 if reply.message.starts_with("代理地址") => "代理地址无效，请填写 HTTP 或 HTTPS 地址，例如 http://127.0.0.1:3000。请勿包含账号、查询参数或片段。",
        400 if reply.message.starts_with("代理目标") => "代理目标受保护，请勿指向面板、管理端口、保留地址或网站自身。",
        400 if reply.message.starts_with("无法解析") => "无法解析代理目标，请检查域名和服务器 DNS。",
        400 => "请检查域名、站点内容或代理地址",
        403 => "面板域名受保护",
        409 if reply.message == "请先启用网站 HTTPS" => "请先申请并启用网站证书",
        404 => "找不到托管网站",
        409 if reply.message.starts_with("域名冲突")=>"域名已被其他网站占用，或已有独立证书",
        409 if reply.message.starts_with("同一目录")=>"该目录已被其他网站使用，请在原网站中添加域名",
        409 if reply.message.contains("绑定证书") => "已绑定证书，请使用停用以保留续期验证",
        409 if reply.message.contains("Nginx") => "Nginx 配置冲突或重载失败，已恢复先前配置",
        409 if reply.message.contains("正在进行") => "另一项网站操作正在进行，请稍后再试",
        409 => "域名已存在或版本有变，请刷新后重试",
        _ => "网站操作失败，请检查网站管理服务日志",
    };
    Err(Error(status, reason))
}
pub async fn list(State(_db): State<Db>, Extension(user): Extension<User>) -> Api {
    user.admin()?;
    let req = Request {
        agree_tos: None,
        action: "list".into(),
        domain: String::new(),
        revision: None,
        html: None,
        port: None,
        upstream: None,
        enabled: None,
        route: None,
        rules: None,
        directory: None,
        root: None,
        aliases: None,
        adopt: false,
        welcome: None,
        remark: None,
        assets: None,
    };
    response(execute(req).await?)
}

async fn certificate(db: Db, owner: String, req: Request) -> Result<i64> {
    let name = owner.clone();
    let domain = req.domain.clone();
    let action = format!("certificate_{}", req.action);
    let label = format!(
        "{} · {}",
        domain,
        match req.action.as_str() {
            "issue" => "申请证书",
            "renew" => "检查续期",
            _ => "续期演练",
        }
    );
    let id=db.run(move|c|{
        if c.execute("INSERT INTO jobs(kind,owner,stage,detail) VALUES('certificate',?,'running',?) ON CONFLICT DO NOTHING",params![name,label])?!=1 {
            return Err(Error(S::CONFLICT,"已有证书任务在运行，请稍后再试"));
        }
        Ok(c.last_insert_rowid())
    }).await?;
    tokio::spawn(async move {
        let success = match req.action.as_str() {
            "issue" => "证书已签发，HTTPS 已启用",
            "renew" => "已完成续期检查，仅在到期窗口内更新",
            _ => "续期演练成功，线上证书保持不变",
        };
        let (stage, status, message) = match execute(req).await {
            Ok(reply) if reply.code == 0 => ("done", "success", success.to_owned()),
            Ok(reply) => ("failed", "failed", reply.message),
            Err(e) => ("failed", "failed", e.1.to_owned()),
        };
        if let Err(e) = db
            .run(move |c| {
                let tx = c.transaction()?;
                tx.execute(
                    "UPDATE jobs SET stage=?,detail=?,finished_at=unixepoch() WHERE id=?",
                    params![stage, format!("{domain} · {message}"), id],
                )?;
                audit(&tx, &owner, &action, &domain, status)?;
                tx.commit()?;
                Ok(())
            })
            .await
        {
            eprintln!("certificate job {id}: {e:?}")
        }
    });
    Ok(id)
}

pub async fn operate(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Json(mut req): Json<Request>,
) -> Api {
    user.admin()?;
    if req.assets.is_some() || !req.valid() || matches!(req.action.as_str(), "list" | "snapshot") {
        return Err(Error::invalid("请检查网站域名和操作类型"));
    }
    if let Some(directory) = req.directory.take() {
        if !matches!(req.action.as_str(), "create" | "update")
            || req.port.is_some()
            || req.html.is_some()
        {
            return Err(Error::invalid("目录仅适用于静态网站"));
        }
        req.assets = Some(
            crate::files::workspace(&db, move |root| {
                let path = crate::files::resolve(root, &directory, false)?;
                crate::static_site::read(&path).map_err(Error::invalid)
            })
            .await?,
        );
    }
    if req.certificate_job() {
        let id = tokio::spawn(certificate(db, user.name, req))
            .await
            .map_err(Error::internal)??;
        return ok(json!({"task_id":id}));
    }
    if matches!(req.action.as_str(), "read" | "access_log" | "error_log") {
        return response(execute(req).await?);
    }
    let result = tokio::spawn(async move {
        let action = format!("website_{}", req.action);
        let domain = req.domain.clone();
        let result = execute(req).await;
        let status = if result.as_ref().is_ok_and(|r| r.code == 0) {
            "success"
        } else {
            "failed"
        };
        db.run(move |c| audit(c, &user.name, &action, &domain, status))
            .await?;
        result
    })
    .await
    .map_err(Error::internal)??;
    response(result)
}

pub async fn setup(State(db): State<Db>, Extension(user): Extension<User>) -> Api {
    user.admin()?;
    let info=tokio::task::spawn_blocking(move||{
   let has_backup=std::fs::read_dir(db.root.join("backups")).is_ok_and(|mut files|files.any(|item|item.is_ok_and(|entry|entry.file_type().is_ok_and(|k|k.is_file())&&entry.path().extension().is_some_and(|e|e=="sqlite3"))));
   let modules=send("ARMGUARD_ADMIN_SOCKET",&json!({"op":"modules"}),20).ok().filter(|r|r.code==0).map(|r|r.data);
   json!({"initial":crate::auth::needs_password_change(&db.root),"backup":has_backup,"vault":crate::vault::ready(),"modules":modules})
 }).await.map_err(Error::internal)?;
    ok(info)
}
// Keep memory independent of file size. A request waits for the complete chunk
// before opening a short-lived management socket, even on slow connections.
pub async fn transfer(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    body: axum::body::Body,
) -> Result<axum::response::Response> {
    use crate::hosting_protocol::{Transfer, HEADER_MAX, PART_SIZE};
    use axum::response::IntoResponse;
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    user.admin()?;
    let _slot = SLOTS
        .try_acquire()
        .map_err(|_| Error(S::TOO_MANY_REQUESTS, "传输繁忙，请稍后继续"))?;
    let bytes = tokio::time::timeout(
        Duration::from_secs(180),
        axum::body::to_bytes(body, PART_SIZE + HEADER_MAX),
    )
    .await
    .map_err(|_| Error(S::REQUEST_TIMEOUT, "传输超时"))?
    .map_err(|_| Error(S::PAYLOAD_TOO_LARGE, "每片最多 4 MiB"))?;
    let invalid = || Error::invalid("请检查传输参数");
    let n = bytes
        .iter()
        .take(HEADER_MAX)
        .position(|c| *c == b'\n')
        .ok_or_else(invalid)?;
    let q: Transfer = serde_json::from_slice(&bytes[..n]).map_err(|_| invalid())?;
    if q.path.len() > 4095
        || q.name.len() > 255
        || !matches!(
            q.action.as_str(),
            "inspect" | "start" | "part" | "status" | "cancel" | "finish" | "read"
        )
    {
        return Err(invalid());
    }
    // Reserve one frame for downloads and slice off the header without shifting the payload.
    let capacity = if q.action == "read" {
        q.size.saturating_sub(q.offset).min(PART_SIZE as u64) as usize + HEADER_MAX + 1
    } else {
        HEADER_MAX
    };
    let (reply, raw) = tokio::task::spawn_blocking(move || -> Result<(Reply, axum::body::Bytes)> {
        let missing = Error(
            S::SERVICE_UNAVAILABLE,
            "宿主机文件服务未连接，请检查安装版本",
        );
        let mut stream =
            UnixStream::connect(std::env::var_os("ARMGUARD_ADMIN_SOCKET").ok_or(missing)?)?;
        stream.set_read_timeout(Some(Duration::from_secs(28)))?;
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
        stream.write_all(&[0])?;
        stream.write_all(&bytes)?;
        stream.shutdown(Shutdown::Write)?;
        let mut buf = Vec::with_capacity(capacity);
        stream
            .take((PART_SIZE + HEADER_MAX + 1) as u64)
            .read_to_end(&mut buf)?;
        let split = buf
            .iter()
            .take(HEADER_MAX)
            .position(|c| *c == b'\n')
            .ok_or(Error(S::BAD_GATEWAY, "请同步升级文件管理服务"))?;
        let reply: Reply = serde_json::from_slice(&buf[..split]).map_err(Error::internal)?;
        Ok((reply, axum::body::Bytes::from(buf).slice(split + 1..)))
    })
    .await
    .map_err(Error::internal)??;
    let ok = reply.code == 0;
    if !ok
        || matches!(q.action.as_str(), "finish" | "cancel")
        || q.action == "read" && q.offset == 0
    {
        let action = match q.action.as_str() {
            "read" => "host_download",
            "cancel" => "host_cancel",
            _ => "host_upload",
        };
        let label = format!("/{}/{}", q.path, q.name);
        db.run(move |c| {
            audit(
                c,
                &user.name,
                action,
                &label,
                if ok { "success" } else { "failed" },
            )
        })
        .await?;
    }
    if !ok {
        return Ok((
            S::from_u16(reply.code).unwrap_or(S::BAD_GATEWAY),
            Json(reply),
        )
            .into_response());
    }
    if q.action == "read" {
        let revision = reply.data["id"].as_str().ok_or_else(invalid)?;
        if reply.data["length"].as_u64() != Some(raw.len() as u64) {
            return Err(Error(S::BAD_GATEWAY, "下载中断，请重试"));
        }
        return Ok((
            [
                ("content-type", "application/octet-stream"),
                ("cache-control", "no-store"),
                ("x-file-revision", revision),
            ],
            raw,
        )
            .into_response());
    }
    Ok(Json(reply).into_response())
}

#[path = "module_jobs.rs"]
mod module_jobs;

// Bound concurrent JSON extraction even when text consists entirely of escaped bytes.
pub async fn limit_admin(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Result<axum::response::Response> {
    static LARGE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let small = req
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok()?.parse::<usize>().ok())
        .is_some_and(|n| n <= 320 * 1024);
    let _permit = if small {
        None
    } else {
        Some(
            LARGE
                .try_acquire()
                .map_err(|_| Error(S::CONFLICT, "正在保存其他大文件，请稍后重试"))?,
        )
    };
    Ok(next.run(req).await)
}
pub async fn admin(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Json(req): Json<crate::hosting_protocol::Admin>,
) -> Result<axum::response::Response> {
    use axum::response::IntoResponse;
    user.admin()?;
    if !matches!(
        req.op.as_str(),
        "modules"
            | "xray"
            | "panel_access"
            | "toolbox"
            | "security_fw"
            | "security_ssh"
            | "remote_download"
            | "panel_update"
            | "panel_release"
            | "update_status"
            | "initialize"
            | "module_info"
            | "module_service"
            | "module_change"
            | "list"
            | "read"
            | "chmod"
            | "mkdir"
            | "save"
            | "rename"
            | "move"
            | "copy"
            | "zip"
            | "extract"
            | "trash"
            | "recycle"
            | "recover"
    ) || req.path.len() > 1024
        || req.scope.len() > 10
        || req.name.len() > 255
        || req.target.len() > 1024
    {
        return Err(Error::invalid("请检查操作和文件名"));
    }
    if matches!(req.op.as_str(), "initialize" | "module_service")
        || req.op == "module_change"
            && matches!(req.scope.as_str(), "check" | "apply" | "config" | "revert")
    {
        let id = module_jobs::submit(db, user.name, req).await?;
        return Ok(ok(json!({"task_id":id,"running":true,"ready":false}))?.into_response());
    }
    let action = format!("host_{}", req.op);
    let label = if req.op == "xray" {
        xray_label(&req.name).to_owned()
    } else {
        format!("{}:{}/{} {}", req.scope, req.path, req.name, req.target)
    };
    let wait = if matches!(
        req.op.as_str(),
        "remote_download" | "copy" | "zip" | "extract" | "xray"
    ) || (req.op == "toolbox" && matches!(req.scope.as_str(), "swap" | "mirror") && req.name != "read")
        || (req.op == "security_fw" && matches!(req.name.as_str(), "install" | "toggle" | "forward_save"))
        || (req.op == "security_ssh" && matches!(req.name.as_str(), "f2b_install" | "f2b_toggle"))
    {
        235
    } else {
        25
    };
    let is_read_only = (req.op == "xray" && matches!(req.name.as_str(), "status" | "inspect" | "releases" | "certs" | "logs" | "node" | "probe"))
        || (req.op == "toolbox" && matches!(req.name.as_str(), "read" | "test" | "bench"))
        || (req.op == "security_fw" && req.name == "read")
        || (req.op == "security_ssh"
            && matches!(
                req.name.as_str(),
                "read" | "accounts" | "account_keys_read" | "root_key_read" | "logs" | "f2b_logs"
            ));
    let modules = req.op == "modules";
    let result = tokio::task::spawn_blocking(move || send("ARMGUARD_ADMIN_SOCKET", &req, wait))
        .await
        .map_err(Error::internal)?;
    if !(action == "host_panel_access" && label.starts_with("read:"))
        && !is_read_only
        && !matches!(
            action.as_str(),
            "host_update_status"
                | "host_modules"
                | "host_module_info"
                | "host_list"
                | "host_recycle"
        )
    {
        let status = if result.as_ref().is_ok_and(|r| r.code == 0) {
            "success"
        } else {
            "failed"
        };
        db.run(move |c| audit(c, &user.name, &action, &label, status))
            .await?;
    }
    let mut reply = result.map_err(|_| {
        Error(
            S::SERVICE_UNAVAILABLE,
            "系统管理未连接，请运行 armguard doctor",
        )
    })?;
    if modules && reply.code == 0 && reply.data["running"] == false {
        if let Some((app, phase)) = reply.data["last"].as_str().and_then(|s| s.split_once(' ')) {
            if !matches!(phase, "done" | "checked" | "updated") {
                let hint = module_jobs::failure_hint(app, phase);
                reply.data["hint"] = json!(hint);
            }
        }
    }
    let status = if reply.code == 0 {
        S::OK
    } else {
        S::from_u16(reply.code).unwrap_or(S::BAD_GATEWAY)
    };
    Ok((status, Json(reply)).into_response())
}

pub async fn services(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Json(req): Json<crate::hosting_protocol::ServiceRequest>,
) -> Api {
    user.admin()?;
    if !req.allowed() {
        return Err(Error(S::FORBIDDEN, "该服务操作未获准"));
    }
    let action = format!("service_{}", req.operation);
    let unit = req.unit.clone();
    let result = tokio::task::spawn_blocking(move || {
        let endpoint = if std::env::var_os("ARMGUARD_ADMIN_SOCKET").is_some() {
            "ARMGUARD_ADMIN_SOCKET"
        } else {
            "ARMGUARD_WEB_SOCKET"
        };
        send(endpoint, &req, 25)
    })
    .await
    .map_err(Error::internal)?;
    if !unit.is_empty() {
        let status = if result.as_ref().is_ok_and(|r| r.code == 0) {
            "success"
        } else {
            "failed"
        };
        db.run(move |c| audit(c, &user.name, &action, &unit, status))
            .await?;
    }
    let reply = result.map_err(|_| {
        Error(
            S::SERVICE_UNAVAILABLE,
            "系统管理服务未连接，请在服务器运行 armguard doctor",
        )
    })?;
    if reply.code != 0 {
        return Err(Error(S::CONFLICT, "操作未完成，请核对系统服务状态或配置"));
    }
    ok(reply.data)
}

// Keep the contents outside the web root and never include certificate material.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiteCopy {
    action: String,
    domain: Option<String>,
    id: Option<String>,
}
pub async fn backup_site(db: &Db, domain: String) -> Result<String> {
    let req = Request {
        agree_tos: None,
        domain: domain.clone(),
        action: "snapshot".into(),
        html: None,
        revision: None,
        enabled: None,
        port: None,
        upstream: None,
        route: None,
        rules: None,
        directory: None,
        root: None,
        aliases: None,
        adopt: false,
        welcome: None,
        remark: None,
        assets: None,
    };
    if !req.valid() {
        return Err(Error::invalid("网站域名无效"));
    }
    let dir = db.root.join("site-copies");
    tokio::task::spawn_blocking(move || {
        use std::io::{BufRead, BufReader};
        std::fs::create_dir_all(&dir)?;
        let mut socket = archive_socket()?;
        serde_json::to_writer(&mut socket, &req).map_err(Error::internal)?;
        socket.shutdown(Shutdown::Write)?;
        let mut input = BufReader::new(socket);
        let mut line = Vec::new();
        input
            .by_ref()
            .take(8 * 1024 * 1024)
            .read_until(b'\n', &mut line)?;
        let reply: Reply = serde_json::from_slice(&line).map_err(|_| OFFLINE)?;
        let mut data = response(reply)?.0["data"].take();
        data["domain"] = json!(domain);
        let key = crate::auth::secret();
        let tmp = dir.join(format!("{key}.tmp"));
        let result = (|| -> Result<()> {
            let mut f = std::fs::File::create_new(&tmp)?;
            serde_json::to_writer(&mut f, &data).map_err(Error::internal)?;
            if let Some(bytes) = data["zip_size"].as_u64() {
                f.write_all(b"\n")?;
                if bytes > MAX_ZIP || std::io::copy(&mut input.take(bytes + 1), &mut f)? != bytes {
                    return Err(BROKEN);
                }
            }
            f.sync_all()?;
            std::fs::rename(&tmp, dir.join(format!("{key}.agsite")))?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(tmp);
        }
        result.map(|_| key)
    })
    .await
    .map_err(Error::internal)?
}

const MAX_ZIP: u64 = 1056 * 1024 * 1024;
const BROKEN: Error = Error(S::BAD_REQUEST, "网站备份不完整或格式错误");
fn archive_socket() -> Result<UnixStream> {
    let s = UnixStream::connect(std::env::var_os("ARMGUARD_WEB_SOCKET").ok_or(OFFLINE)?)
        .map_err(|_| OFFLINE)?;
    s.set_read_timeout(Some(Duration::from_secs(245)))?;
    s.set_write_timeout(Some(Duration::from_secs(245)))?;
    Ok(s)
}
pub(crate) fn copy_path(dir: &std::path::Path, key: &str) -> std::path::PathBuf {
    let current = dir.join(format!("{key}.agsite"));
    if current.exists() {
        current
    } else {
        dir.join(format!("{key}.json"))
    }
}
// Existing copies are JSON only. A new archive is one JSON header and optional ZIP.
pub(crate) fn copy_header(path: &std::path::Path) -> Result<(serde_json::Value, u64)> {
    use std::io::BufRead;
    let f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let mut line = Vec::new();
    std::io::BufReader::new(f)
        .take(8 * 1024 * 1024)
        .read_until(b'\n', &mut line)?;
    let data: serde_json::Value = serde_json::from_slice(&line).map_err(|_| BROKEN)?;
    let count = data["zip_size"].as_u64().unwrap_or(0);
    if count > MAX_ZIP
        || count + line.len() as u64 != len
        || !data["domain"]
            .as_str()
            .is_some_and(crate::hosting_protocol::domain_valid)
    {
        return Err(BROKEN);
    }
    Ok((data, line.len() as u64))
}
fn restore_archive(req: Request, path: std::path::PathBuf, start: u64) -> Result<Reply> {
    use std::io::{Seek, SeekFrom};
    let mut src = std::fs::File::open(path)?;
    src.seek(SeekFrom::Start(start))?;
    let mut s = archive_socket()?;
    s.write_all(&[0])?;
    serde_json::to_writer(&mut s, &req).map_err(Error::internal)?;
    s.write_all(b"\n")?;
    std::io::copy(&mut src, &mut s)?;
    s.shutdown(Shutdown::Write)?;
    serde_json::from_reader(s.take(1024 * 1024)).map_err(|_| BROKEN)
}
pub async fn copies(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Json(change): Json<SiteCopy>,
) -> Api {
    user.admin()?;
    let dir = db.root.join("site-copies");
    tokio::fs::create_dir_all(&dir).await?;
    if change.action == "list" {
        let root = db.root.clone();
        return ok(tokio::task::spawn_blocking(move||->Result<serde_json::Value>{
            let mut rows=vec![];
            for (kind,scope) in [("site",dir),("panel",root.join("backups"))]{
                if !scope.is_dir(){continue}
                for file in std::fs::read_dir(scope)?{
                    let file=file?;
                    if !file.file_type()?.is_file(){continue}
                    let name=file.file_name().to_string_lossy().to_string();
                    let domain=if kind=="site"{
                        if !name.strip_suffix(".agsite").or_else(||name.strip_suffix(".json")).is_some_and(crate::vault::valid_id){continue}
                        let Ok((meta,_))=copy_header(&file.path())else{continue};
                        meta["domain"].as_str().unwrap_or_default().to_owned()
                    }else{
                        if !name.ends_with(".sqlite3"){continue}
                        String::new()
                    };
                    let m=file.metadata()?;
                    rows.push(json!({"engine":kind,"name":domain,"id":name.trim_end_matches(".json").trim_end_matches(".agsite"),"size":m.len(),"created_at":m.modified()?.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()}));
                }
            }
            rows.sort_by_key(|v|std::cmp::Reverse(v["created_at"].as_u64()));
            Ok(json!({"list":rows}))
        }).await.map_err(Error::internal)??);
    }
    let domain = change
        .domain
        .filter(|d| crate::hosting_protocol::domain_valid(d))
        .ok_or(Error::invalid("域名无效"))?;
    let mut req = Request {
        agree_tos: None,
        domain: domain.clone(),
        action: "snapshot".into(),
        html: None,
        revision: None,
        enabled: None,
        port: None,
        upstream: None,
        route: None,
        rules: None,
        directory: None,
        root: None,
        aliases: None,
        adopt: false,
        welcome: None,
        remark: None,
        assets: None,
    };
    let action = change.action;
    let label = domain.clone();
    let result: Result<serde_json::Value> = async {
        match action.as_str() {
            "backup" => {
                let key = backup_site(&db, domain).await?;
                Ok(json!({"id":key}))
            }
            "restore" => {
                let key = change
                    .id
                    .filter(|id| crate::vault::valid_id(id))
                    .ok_or(Error::invalid("无效备份"))?;
                let path = copy_path(&dir, &key);
                let p = path.clone();
                let (data, offset) = tokio::task::spawn_blocking(move || copy_header(&p))
                    .await
                    .map_err(Error::internal)??;
                let zipped = data["zip_size"].as_u64().is_some_and(|n| n > 0);
                if zipped && !data["root"].is_string() {
                    return Err(BROKEN);
                }
                req.action = "create".into();
                req.enabled = Some(false);
                req.port = data["port"].as_u64().and_then(|p| u16::try_from(p).ok());
                req.upstream = serde_json::from_value(data["upstream"].clone())
                    .map_err(|_| Error::invalid("网站代理地址备份损坏"))?;
                req.rules = serde_json::from_value(data["rules"].clone())
                    .map_err(|_| Error::invalid("网站规则备份损坏"))?;
                req.route = data["route"].as_str().map(str::to_string);
                req.remark = data["remark"].as_str().map(str::to_owned);
                if data["root"].is_string() {
                    if !zipped && data["assets"].is_null() {
                        return Err(Error::invalid("备份缺少网站文件"));
                    }
                    // Never restore files into a path supplied by a backup.
                    req.root = Some(format!("/www/wwwroot/{domain}"));
                }
                if !data["assets"].is_null() {
                    req.assets = Some(
                        serde_json::from_value(data["assets"].clone())
                            .map_err(|_| Error::invalid("网站目录备份损坏"))?,
                    );
                } else if !zipped && req.port.is_none() && req.upstream.is_none() {
                    req.html = data["html"].as_str().map(str::to_owned)
                }
                if !req.valid() {
                    return Err(Error::invalid("备份无效"));
                }
                let reply = if zipped {
                    tokio::task::spawn_blocking(move || restore_archive(req, path, offset))
                        .await
                        .map_err(Error::internal)??
                } else {
                    execute(req).await?
                };
                let _ = response(reply)?;
                Ok(json!({}))
            }
            _ => Err(Error::invalid("无效操作")),
        }
    }
    .await;
    let status = if result.is_ok() { "success" } else { "failed" };
    db.run(move |c| audit(c, &user.name, &format!("website_{action}"), &label, status))
        .await?;
    ok(result?)
}

// Only whitelisted operation names belong in audit records, never credentials or caller-supplied labels.
pub fn xray_label(action: &str) -> &str {
    match action {
        "validate" | "enable" | "install" | "adopt" | "start" | "stop" | "restart" |
        "boot" | "save" | "delete" | "toggle" | "share" | "share443" | "prepare443" |
        "certbot" | "issue" | "import" | "self" | "uninstall" | "purge" | "device" | "pin" | "sync" => action,
        _ => "xray"
    }
}

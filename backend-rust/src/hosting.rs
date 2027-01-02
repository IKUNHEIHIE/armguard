//! The unprivileged HTTP server can only submit typed operations to the local broker.
use crate::{
    auth::User,
    db::{audit, Db},
    jobs::Task,
    error::{ok, Api, Error, Result},
    hosting_protocol::{Reply, Request},
};
use axum::{extract::State, http::StatusCode as S, Extension, Json};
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
            &json!({"op":"prepare_https","target":req.domain,"revision":req.revision}),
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
        422 if reply.message.starts_with("证书未")=>"证书验证失败，请检查有效期、域名覆盖和中间证书链",
        422 if reply.message.starts_with("证书格式")=>"请输入正确的 PEM 证书链和匹配的未加密私钥",
        409 if reply.message.starts_with("证书由")=>"该证书由 Certbot 或外部链接管理，无法直接覆盖",
        409 if reply.message.starts_with("证书签名")=>"找不到待签发的 CSR，请重新生成",
        409 if reply.message.starts_with("证书部署")=>"Nginx 检查失败，已恢复旧证书",
        409 if reply.message.starts_with("检测到面板外")=>"检测到面板外修改，请先在 Nginx 规则中预览并核对差异",
        409 if reply.message.starts_with("域名、证书")=>"域名、证书状态或目录已改变，无法仅回退配置",
        409 if reply.message.starts_with("当前 Nginx")=>"当前 Nginx 版本或模块不支持所选 HTTP 协议",
        409 if reply.message.starts_with("共享 443")=>"共享 443 仅支持双栈，不能同时启用 HTTP/3",
        422 if reply.message.starts_with("请检查代理超时")=>"请检查代理超时、监听方式和请求头，不允许变量、保留字段或重复名称",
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
    response(inventory().await?)
}

async fn inventory()->Result<Reply>{
    let req = Request {
        eab: None,
        preview: false,
        confirm: None,
        version: None,
        pem: None,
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
    execute(req).await
}

pub async fn earliest_expiry() -> Option<i64> {
    let reply=inventory().await.ok()?;
    if reply.code!=0{return None}
    ["list","panels","standalone"].iter()
        .filter_map(|key|reply.data[*key].as_array()).flatten()
        .filter_map(|host| host["certificate"]["expires"].as_i64()).min()
}

async fn certificate(db: Db, owner: String, req: Request) -> Result<i64> {
    let renewal = req.action == "renew";
    let (verb, success) = match req.action.as_str() {
        "issue" => ("申请证书", "证书已签发，HTTPS 已启用"),
        "renew" => ("检查续期", "已完成续期检查，仅在到期窗口内更新"),
        _ => ("续期演练", "续期演练成功，线上证书保持不变"),
    };
    Task {
        kind: "certificate".into(),
        label: format!("{} · {verb}", req.domain),
        action: format!("certificate_{}", req.action),
        target: Some(req.domain.clone()),
        conflict: "已有证书任务在运行，请稍后再试",
    }
    .start(db, owner, move |_| async move {
        match execute(req).await {
            Ok(reply) if reply.code == 0 => Ok(match reply.data["renewal_result"]["outcome"].as_str() {
                Some("renewed") if renewal => "已完成续期检查，证书已换发",
                Some("unchanged") if renewal => "已完成续期检查，本次未换发证书",
                _ => success,
            }.to_owned()),
            Ok(reply) => Err(reply.message),
            Err(e) => Err(e.1.to_owned()),
        }
    })
    .await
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
        let id = certificate(db, user.name, req).await?;
        return ok(json!({"task_id":id}));
    }
    if req.preview || matches!(req.action.as_str(), "read" | "access_log" | "error_log" | "history") {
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
mod panel_update;
pub(crate) use panel_update::resume_update;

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
    if req.op == "xray" && req.name == "plugin_update" {
        let id = Task {
            kind: "xray_update".into(),
            label: "Xray 管理插件".into(),
            action: "host_xray".into(),
            target: Some("plugin_update".into()),
            conflict: "已有插件更新任务",
        }.start(db, user.name, move |_| async move {
            let reply = module_jobs::dispatch(req).await?;
            Ok(format!("已更新到 {}",reply.data["version"].as_str().unwrap_or_default()))
        }).await?;
        return Ok(ok(json!({"task_id":id}))?.into_response());
    }
    if req.op == "panel_update" && req.scope == "background" {
        let version = req.name.clone();
        let id = panel_update::submit(db, user.name, req).await?;
        return Ok(ok(json!({"task_id":id,"state":"running","version":version}))?.into_response());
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
    let is_read_only = (req.op == "xray" && matches!(req.name.as_str(), "status" | "plugin_check" | "plugin_ui" | "inspect" | "releases" | "certs" | "logs" | "node" | "probe"))
        || (req.op == "toolbox" && matches!(req.name.as_str(), "read" | "test" | "bench"))
        || (req.op == "security_fw" && matches!(req.name.as_str(),"read"|"network"|"probe"))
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
            "系统管理未连接，请运行 mintpanel doctor",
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
            "系统管理服务未连接，请在服务器运行 mintpanel doctor",
        )
    })?;
    if reply.code != 0 {
        return Err(Error(S::CONFLICT, "操作未完成，请核对系统服务状态或配置"));
    }
    ok(reply.data)
}

mod site_copies;
pub(crate) use site_copies::{backup_site, copies, copy_header, copy_path};
pub(crate) use site_copies::start_site_backup;

// Only whitelisted operation names belong in audit records, never credentials or caller-supplied labels.
pub fn xray_label(action: &str) -> &str {
    match action {
        "validate" | "enable" | "plugin_remove" | "install" | "adopt" | "start" | "stop" | "restart" |
        "boot" | "save" | "delete" | "toggle" | "share" | "share443" | "prepare443" |
        "certbot" | "issue" | "import" | "self" | "uninstall" | "purge" | "device" | "pin" | "sync" => action,
        _ => "xray"
    }
}

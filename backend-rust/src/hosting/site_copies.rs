//! Website archive streaming and restore. Old synchronous callers keep their response.
use super::{
    audit, execute, json, ok, response, Api, Db, Duration, Error, Extension, Json, Read, Reply,
    Request, Result, Shutdown, State, Task, UnixStream, User, Write, OFFLINE, S,
};

// Keep the contents outside the web root and never include certificate material.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiteCopy {
    action: String,
    domain: Option<String>,
    id: Option<String>,
    #[serde(default)]
    background: bool,
}
fn site_request(domain: String, action: &str) -> Request {
    Request {
        eab: None,
        preview: false,
        confirm: None,
        version: None,
        pem: None,
        agree_tos: None,
        domain,
        action: action.into(),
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
    }
}

pub async fn backup_site(db: &Db, domain: String) -> Result<String> {
    let req = site_request(domain.clone(), "snapshot");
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
fn list_copies(root: &std::path::Path) -> Result<serde_json::Value> {
    let mut rows = Vec::new();
    for (kind, scope) in [
        ("site", root.join("site-copies")),
        ("panel", root.join("backups")),
    ] {
        if !scope.is_dir() {
            continue;
        }
        for item in std::fs::read_dir(scope)? {
            let file = item?;
            if !file.file_type()?.is_file() {
                continue;
            }
            let name = file.file_name().to_string_lossy().into_owned();
            let (id, domain) = if kind == "site" {
                let Some(id) = name
                    .strip_suffix(".agsite")
                    .or_else(|| name.strip_suffix(".json"))
                    .filter(|id| crate::vault::valid_id(id))
                else {
                    continue;
                };
                let Ok((meta, _)) = copy_header(&file.path()) else {
                    continue;
                };
                (id, meta["domain"].as_str().unwrap_or_default().to_owned())
            } else {
                if !name.ends_with(".sqlite3") {
                    continue;
                }
                (name.as_str(), String::new())
            };
            let m = file.metadata()?;
            let created_at = m
                .modified()?
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            rows.push(
                json!({"engine":kind,"name":domain,"id":id,"size":m.len(),"created_at":created_at}),
            );
        }
    }
    rows.sort_by_key(|v| std::cmp::Reverse(v["created_at"].as_u64()));
    Ok(json!({"list":rows}))
}

pub(crate) async fn start_site_backup(
    db: Db,
    owner: String,
    domain: String,
    previous: Option<i64>,
) -> Api {
    let worker = db.clone();
    let id = Task {
        kind: "site_backup".into(),
        label: domain.clone(),
        action: "website_backup".into(),
        target: Some(domain.clone()),
        conflict: "同类网站任务正在运行，请在任务中心查看",
    }
    .start_after(db, owner, previous, move |_| async move {
        backup_site(&worker, domain)
            .await
            .map(|_| "已完成备份，可在备份中恢复到新域名".to_owned())
            .map_err(|e| e.1.to_owned())
    })
    .await?;
    ok(json!({"task_id":id}))
}

pub async fn copies(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Json(change): Json<SiteCopy>,
) -> Api {
    user.admin()?;
    if change.action == "list" {
        return ok(tokio::task::spawn_blocking(move || list_copies(&db.root))
            .await
            .map_err(Error::internal)??);
    }
    let domain = change
        .domain
        .filter(|d| crate::hosting_protocol::domain_valid(d))
        .ok_or(Error::invalid("域名无效"))?;
    let action = change.action;
    match action.as_str() {
        "backup" if change.background => {
            return start_site_backup(db, user.name, domain, None).await
        }
        "backup" => {}
        "restore" if change.id.as_deref().is_some_and(crate::vault::valid_id) => {}
        "restore" => return Err(Error::invalid("无效备份")),
        _ => return Err(Error::invalid("无效操作")),
    };
    let label = domain.clone();
    if change.background {
        let worker = db.clone();
        let id = Task {
            kind: "site_restore".into(),
            label,
            action: format!("website_{action}"),
            target: Some(domain.clone()),
            conflict: "同类网站任务正在运行，请在任务中心查看",
        }
        .start(db, user.name, move |_| async move {
            perform(&worker, domain, &action, change.id)
                .await
                .map(|_| "已恢复到新域名，请核对网站后再启用".to_owned())
                .map_err(|e| e.1.to_owned())
        })
        .await?;
        return ok(json!({"task_id":id}));
    }
    let result = perform(&db, domain, &action, change.id).await;
    let status = if result.is_ok() { "success" } else { "failed" };
    db.run(move |c| audit(c, &user.name, &format!("website_{action}"), &label, status))
        .await?;
    ok(result?)
}

async fn perform(
    db: &Db,
    domain: String,
    action: &str,
    id: Option<String>,
) -> Result<serde_json::Value> {
    let dir = db.root.join("site-copies");
    match action {
        "backup" => {
            let key = backup_site(db, domain).await?;
            Ok(json!({"id":key}))
        }
        "restore" => {
            let key = id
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
            let mut req = site_request(domain.clone(), "create");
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

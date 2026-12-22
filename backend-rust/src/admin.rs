//! Called exclusively by the local root management socket.
use super::{domain_valid, failure, run, text, Result, BAD};
use crate::protocol::Admin;
#[path = "system_files.rs"]
pub(super) mod system_files;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const STORE: &str = "/srv/armguard";
const PUBLIC: &str = "/var/www/armguard-sites";
const MAX: usize = 48 * 1024;
const BLOCKED: (u16, &str) = (403, "该目录或文件不允许操作");
const STALE: (u16, &str) = (409, "文件已变化或同名目标已存在");
const INVALID: (u16, &str) = (400, "请检查文件名和内容，仅支持 48 KiB 以内的 UTF-8 文本");
fn valid(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 180
        && !s.starts_with('.')
        && !s.contains(['/', '\\'])
        && !s.chars().any(char::is_control)
}
fn safe(m: &fs::Metadata) -> bool {
    m.uid() == 0 && m.mode() & 0o022 == 0 && (m.is_dir() || (m.is_file() && m.nlink() == 1))
}
fn directory(root: &str, s: &str) -> Result<PathBuf> {
    let mut p = PathBuf::from("/");
    if s.len() > 1024 || s.split('/').count() > 16 {
        return Err(INVALID);
    }
    for component in root
        .trim_start_matches('/')
        .split('/')
        .chain(s.split('/').filter(|_| !s.is_empty()))
    {
        if !valid(component) {
            return Err(BLOCKED);
        }
        p.push(component);
        let m = fs::symlink_metadata(&p)
            .map_err(|_| (404, "目录不存在，网站文件需先初始化网站服务"))?;
        if !m.is_dir() || !safe(&m) {
            return Err(BLOCKED);
        }
    }
    Ok(p)
}
fn read(p: &Path) -> Result<(String, String)> {
    let m = fs::symlink_metadata(p).map_err(|_| (404, "找不到文件"))?;
    if !safe(&m) || !m.is_file() {
        return Err(BLOCKED);
    }
    let mut content = String::new();
    fs::File::open(p)
        .map_err(failure)?
        .take(MAX as u64 + 1)
        .read_to_string(&mut content)
        .map_err(|_| INVALID)?;
    if content.len() > MAX || content.contains('\0') {
        return Err(INVALID);
    }
    let hash = format!("{:x}", Sha256::digest(content.as_bytes()));
    Ok((content, hash))
}
const BIN: &str = ".armguard-trash";
const MAX_COPY: u64 = 64 * 1024 * 1024;
fn rename(src: &Path, dst: &Path) -> Result<()> {
    rustix::fs::renameat_with(
        rustix::fs::CWD,
        src,
        rustix::fs::CWD,
        dst,
        rustix::fs::RenameFlags::NOREPLACE,
    )
    .map_err(|err| match err {
        rustix::io::Errno::EXIST => STALE,
        rustix::io::Errno::XDEV => (400, "无法跨磁盘移动，请先复制文件"),
        rustix::io::Errno::INVAL => (400, "不能移动到自身的子目录"),
        _ => (409, "移动失败，请检查目标路径并刷新"),
    })
}
fn checked(path: &Path) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(path).map_err(|_| (404, "项目不存在，请刷新"))?;
    if !safe(&m) {
        return Err(BLOCKED);
    }
    Ok(m)
}
fn recycle(dir: &Path, req: &Admin) -> Result<Value> {
    let bin = dir.join(BIN);
    if !bin.try_exists().map_err(failure)? {
        if req.op == "recycle" {
            return Ok(json!({"root":STORE,"entries":[],"truncated":false}));
        }
        if req.op != "trash" {
            return Err(STALE);
        }
        fs::create_dir(&bin).map_err(failure)?;
    }
    if !checked(&bin)?.is_dir() {
        return Err(BLOCKED);
    }
    if req.op == "recycle" {
        let mut entries = vec![];
        for entry in fs::read_dir(&bin).map_err(failure)?.take(501) {
            let entry = entry.map_err(failure)?;
            let Some(key) = entry.file_name().to_str().map(String::from) else {
                continue;
            };
            let Some((id, name)) = key.split_once('_') else {
                continue;
            };
            if !valid(name) || !valid_id(id) {
                continue;
            }
            let Ok(m) = checked(&entry.path()) else {
                continue;
            };
            entries.push(json!({"name":name,"id":id,"dir":m.is_dir(),"size":m.len(),"mode":format!("{:04o}",m.mode()&0o777),"modified":m.mtime()}));
        }
        let truncated = entries.len() > 500;
        entries.truncate(500);
        return Ok(json!({"root":STORE,"entries":entries,"truncated":truncated}));
    }
    if !valid(&req.name) {
        return Err(INVALID);
    }
    if req.op == "trash" {
        let src = dir.join(&req.name);
        checked(&src)?;
        rename(
            &src,
            &bin.join(format!("{}_{}", super::revision()?, req.name)),
        )?;
    } else {
        let id = req
            .revision
            .as_deref()
            .filter(|id| valid_id(id))
            .ok_or(INVALID)?;
        if !valid(&req.target) {
            return Err(INVALID);
        }
        let src = bin.join(format!("{id}_{}", req.name));
        checked(&src)?;
        rename(&src, &dir.join(&req.target))?;
    }
    fs::File::open(bin)
        .and_then(|f| f.sync_all())
        .map_err(failure)?;
    fs::File::open(dir)
        .and_then(|f| f.sync_all())
        .map_err(failure)?;
    Ok(json!({}))
}
fn valid_id(id: &str) -> bool {
    id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}
fn transfer(src: &Path, target: &str, copy: bool) -> Result<()> {
    let (parent, name) = target.rsplit_once('/').unwrap_or(("", target));
    if !valid(name) || target.starts_with('/') || target.split('/').count() > 16 {
        return Err(INVALID);
    }
    let dest_dir = directory(STORE, parent)?;
    let dest = dest_dir.join(name);
    let meta = checked(src)?;
    if copy {
        if !meta.is_file() || meta.len() > MAX_COPY {
            return Err((400, "仅可复制 64 MiB 内的普通文件"));
        }
        let mut input = fs::File::open(src).map_err(failure)?.take(MAX_COPY + 1);
        let tmp = dest_dir.join(format!(".ag-{}", super::revision()?));
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(failure)?;
        let result = (|| {
            if std::io::copy(&mut input, &mut out).map_err(failure)? != meta.len() {
                return Err(STALE);
            }
            out.sync_all().map_err(failure)?;
            rename(&tmp, &dest)
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result?;
    } else {
        rename(src, &dest)?
    }
    fs::File::open(dest_dir)
        .and_then(|f| f.sync_all())
        .map_err(failure)
}
fn files(r: Admin) -> Result<Value> {
    let root = match r.scope.as_str() {
        "host" => STORE,
        "sites" => PUBLIC,
        _ => return Err(BAD),
    };
    if root == PUBLIC && !matches!(r.op.as_str(), "list" | "read") {
        return Err(BLOCKED);
    }
    // A single lock orders operations spanning two directories.
    let guard = fs::File::open(directory(root, "")?).map_err(failure)?;
    rustix::fs::flock(&guard, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| (409, "目录正忙，请稍后重试"))?;
    let dir = directory(root, &r.path)?;
    if root == STORE
        && !fs::symlink_metadata(Path::new(STORE).join(".armguard-managed"))
            .is_ok_and(|m| safe(&m) && m.is_file())
    {
        return Err((
            403,
            "此目录尚未托管，请在服务器运行 armguard doctor 查看原因",
        ));
    }
    if matches!(r.op.as_str(), "trash" | "recover" | "recycle") {
        return recycle(&dir, &r);
    }
    let guard = fs::File::open(&dir).map_err(failure)?;
    if r.op == "list" {
        let mut entries = vec![];
        let mut iter = fs::read_dir(dir).map_err(failure)?;
        for entry in iter.by_ref().take(501) {
            let entry = entry.map_err(failure)?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !valid(&name) {
                continue;
            }
            let m = fs::symlink_metadata(entry.path()).map_err(failure)?;
            if !safe(&m) {
                continue;
            }
            entries.push(json!({"name":name,"dir":m.is_dir(),"size":m.len(),"mode":format!("{:04o}",m.mode()&0o777),"modified":m.mtime()}));
        }
        let truncated = entries.len() > 500 || iter.next().is_some();
        entries.truncate(500);
        entries.sort_by(|a, b| {
            b["dir"]
                .as_bool()
                .cmp(&a["dir"].as_bool())
                .then(a["name"].as_str().cmp(&b["name"].as_str()))
        });
        return Ok(json!({"root":root,"entries":entries,"truncated":truncated}));
    }
    if !valid(&r.name) {
        return Err(INVALID);
    }
    let path = dir.join(&r.name);
    if r.op == "mkdir" && r.path.split('/').count() >= 16 {
        return Err(INVALID);
    }
    match r.op.as_str() {
        "move" | "copy" => transfer(&path, &r.target, r.op == "copy")?,
        "mkdir" => fs::create_dir(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                STALE
            } else {
                failure(e)
            }
        })?,
        "read" => {
            let (content, revision) = read(&path)?;
            return Ok(json!({"content":content,"revision":revision}));
        }
        "rename" => {
            if !valid(&r.target) {
                return Err(INVALID);
            }
            let m = fs::symlink_metadata(&path).map_err(failure)?;
            if !safe(&m) {
                return Err(BLOCKED);
            }
            rename(&path, &dir.join(&r.target))?;
        }
        "save" => {
            let value = r.content.ok_or(INVALID)?;
            if value.len() > MAX || value.contains('\0') {
                return Err(INVALID);
            }
            if let Some(ref rev) = r.revision {
                if read(&path)?.1 != *rev {
                    return Err(STALE);
                }
            }
            let tmp = dir.join(format!(".ag-{}", super::revision()?));
            let mut out = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)
                .map_err(failure)?;
            let result = (|| {
                out.write_all(value.as_bytes()).map_err(failure)?;
                out.sync_all().map_err(failure)?;
                if r.revision.is_some() {
                    fs::rename(&tmp, &path).map_err(failure)
                } else {
                    fs::hard_link(&tmp, &path).map_err(|_| STALE)
                }
            })();
            let _ = fs::remove_file(&tmp);
            result?;
            guard.sync_all().map_err(failure)?;
            return Ok(json!({"revision":format!("{:x}",Sha256::digest(value.as_bytes()))}));
        }
        _ => return Err(BAD),
    }
    guard.sync_all().map_err(failure)?;
    Ok(json!({}))
}
fn active(name: &str) -> bool {
    run("/usr/bin/systemctl", &["is-active", "--quiet", name])
}
fn ready(name: &str) -> bool {
    match name {
        "web" => {
            active("armguard-web.socket")
                && active("nginx.service")
                && Path::new(super::POLICY).is_file()
        }
        "docker" => active("armguard-ops.socket") && active("docker.service"),
        "mysql" | "postgres" => {
            Path::new(&format!("/etc/armguard-v1/engines/{name}")).is_file()
                && active("armguard-ops.socket")
                && active("docker.service")
                && text(
                    "/usr/bin/timeout",
                    &[
                        "3",
                        "/usr/bin/docker",
                        "inspect",
                        "--format",
                        "{{.State.Running}}",
                        &format!("ag-engine-{name}"),
                    ],
                )
                .is_some_and(|s| s.trim() == "true")
        }
        _ => false,
    }
}
pub fn handle(r: Admin) -> Result<Value> {
    if r.op == "modules" {
        let running = active("armguard-init.service");
        let last = fs::read_to_string("/run/armguard-init.result").unwrap_or_default();
        return Ok(
            json!({"web":ready("web"),"docker":ready("docker"),"mysql":ready("mysql"),"postgres":ready("postgres"),"running":running,"last":last.trim(),"panel":fs::read(super::POLICY).ok().and_then(|b|serde_json::from_slice::<Value>(&b).ok()).and_then(|v|v["panel"].as_str().map(str::to_owned))}),
        );
    }
    if r.op == "initialize" {
        if !matches!(r.name.as_str(), "web" | "docker" | "mysql" | "postgres") {
            return Err(BAD);
        }
        let panel = if r.name == "web" {
            if !domain_valid(&r.target) {
                return Err((400, "请填写需要保护的面板域名"));
            }
            r.target.as_str()
        } else {
            "none"
        };
        if active("armguard-init.service") {
            return Err((409, "已有初始化任务正在运行"));
        }
        if ready(&r.name) {
            return Ok(json!({"ready":true}));
        }
        if !run(
            "/usr/bin/systemd-run",
            &[
                "--quiet",
                "--collect",
                "--no-block",
                "--unit=armguard-init",
                "--property=RuntimeMaxSec=1200",
                "/bin/bash",
                "/opt/armguard-v1/modules/initialize.sh",
                &r.name,
                panel,
            ],
        ) {
            return Err((409, "初始化未启动，请刷新后重试"));
        }
        return Ok(json!({"ready":false}));
    }
    if matches!(r.scope.as_str(), "system" | "binary") {
        return system_files::handle(r);
    }
    files(r)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recycle_ids_are_single_components() {
        assert!(valid_id("a751bb1e-1334-484e-bfb3-cfe01bb68d7d"));
        assert!(!valid_id("bad"));
        assert!(!valid_id(&"/".repeat(36)));
    }
    #[test]
    fn components() {
        for s in ["", "..", ".env", "/etc", "a/b", "x\n", "a\\b"] {
            assert!(!valid(s))
        }
        assert!(valid("笔记 01.txt"))
    }
}

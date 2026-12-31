//! Xray is an optional, local-only extension. All state transitions run through
//! the authenticated admin broker. No daemon, scheduled scans or shell input.
use crate::{domain_valid, protocol::Admin, revision, Failure, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    os::unix::fs::{chown, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
pub(crate) mod certs;
mod nodes;
mod releases;
mod service;
pub(crate) mod shared;
use service::*;
use super::ROOT;
const UNIT: &str = "armguard-xray.service";
const OPT: &str = "/opt/armguard-xray";
const ETC: &str = "/etc/armguard-xray";
const INVALID: Failure = (400, "请检查 Xray 参数和实例");
const IO: Failure = (500, "Xray 文件操作失败，请检查目录、属主和磁盘空间");
const STALE: Failure = (409, "配置或内核已发生变化，请刷新后重新检查");
const UNSAFE: Failure = (
    409,
    "无法无损管理此配置。请检查服务启动参数、安装来源及配置路径和权限",
);
const BUSY: Failure = (409, "另一项 Xray 操作正在执行，请稍后重试");
const CHECK: Failure = (
    422,
    "所选内核未通过配置校验，请检查参数、证书权限和版本兼容性。原配置未更改",
);
const FAIL: Failure = (502, "Xray 未能正常启动或监听端口，已恢复上次配置");
const LIMIT: u64 = 512 * 1024;

fn err(_: std::io::Error) -> Failure {
    IO
}
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn arr(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn hash(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
fn strpath(p: &Path) -> Result<&str> {
    p.to_str().ok_or(INVALID)
}
fn trusted(p: &Path) -> bool {
    p.is_absolute()
        && p.ancestors().all(|a| {
            fs::symlink_metadata(a).is_ok_and(|m| {
                m.uid() == 0
                    && m.mode() & 0o022 == 0
                    && (m.is_dir() || (a == p && m.is_file() && m.nlink() == 1))
            })
        })
}
fn mkdir(p: &Path, mode: u32) -> Result<()> {
    if !p.exists() {
        fs::create_dir(p).map_err(err)?;
    }
    if !trusted(p) || !p.is_dir() {
        return Err(UNSAFE);
    }
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).map_err(err)
}
fn save(path: &Path, data: &[u8], mode: u32, gid: u32) -> Result<()> {
    let parent = path.parent().ok_or(IO)?;
    if !trusted(parent) {
        return Err(UNSAFE);
    }
    let tmp = parent.join(format!(".ag-{}", revision()?));
    let result = (|| {
        let mut f = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(err)?;
        f.write_all(data).map_err(err)?;
        chown(&tmp, Some(0), Some(gid)).map_err(err)?;
        f.set_permissions(fs::Permissions::from_mode(mode))
            .map_err(err)?;
        f.sync_all().map_err(err)?;
        fs::rename(&tmp, path).map_err(err)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
fn store(path: &Path, data: &impl Serialize) -> Result<()> {
    save(
        path,
        &serde_json::to_vec(data).map_err(|_| INVALID)?,
        0o600,
        0,
    )
}
fn command(cmd: &str, args: &[&str], input: &[u8], seconds: &str) -> Result<Vec<u8>> {
    let (status, buf) = command_status(cmd, args, input, seconds)?;
    if !status.success() {
        return Err(IO);
    }
    Ok(buf)
}
fn command_status(
    cmd: &str,
    args: &[&str],
    input: &[u8],
    seconds: &str,
) -> Result<(std::process::ExitStatus, Vec<u8>)> {
    let mut child = Command::new("/usr/bin/timeout")
        .args(["-k", "2", seconds, cmd])
        .args(args)
        .env("LC_ALL", "C")
        .env("GOMAXPROCS", "2")
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(err)?;
    if let Some(mut pipe) = child.stdin.take() {
        let _ = pipe.write_all(input);
    }
    let mut buf = Vec::new();
    child
        .stdout
        .take()
        .ok_or(IO)?
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut buf)
        .map_err(err)?;
    let status = child.wait().map_err(err)?;
    if buf.len() > 4 * 1024 * 1024 {
        return Err(IO);
    }
    Ok((status, buf))
}
fn output(cmd: &str, args: &[&str]) -> String {
    String::from_utf8_lossy(&command(cmd, args, &[], "6").unwrap_or_default())
        .trim()
        .to_owned()
}
fn lock() -> Result<fs::File> {
    let f = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open("/run/armguard-xray.lock")
        .map_err(err)?;
    rustix::fs::flock(&f, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| BUSY)?;
    Ok(f)
}
pub fn diagnostic() -> Result<Value> {
    let mut result = inventory()?;
    result["enabled"] = json!(enabled());
    for row in arr(&result["instances"]) {
        if row["supported"] == true {
            let i = Instance::load(s(&row["unit"]))?;
            i.validate(&i.plan)?;
        }
    }
    Ok(result)
}
pub(super) fn enabled() -> bool {
    Path::new(ROOT).join("enabled").is_file()
}
pub(super) fn prepare(r: Admin) -> Result<Value> {
    let _lock = lock()?;
    shared::prepare(&r.target, r.revision.as_deref())
}
pub fn handle(r: Admin) -> Result<Value> {
    let action = r.name.as_str();
    if action == "status" && !enabled() {
        return Ok(json!({"enabled":false,"instances":[]}));
    }
    let _lock = lock()?;
    if action == "enable" {
        mkdir(Path::new(ROOT), 0o700)?;
        store(&Path::new(ROOT).join("enabled"), &true)?;
    }
    if !enabled() {
        return Err((409, "请先启用 Xray 管理插件"));
    }
    let changed = matches!(
        action,
        "save"
            | "share443"
            | "toggle"
            | "delete"
            | "sync"
            | "adopt"
            | "uninstall"
            | "purge"
            | "install"
    );
    let result = dispatch(r);
    if changed && result.is_ok() {
        let _ = certs::publish();
    }
    result
}
fn dispatch(r: Admin) -> Result<Value> {
    let action = r.name.as_str();
    let raw = r.content.as_deref().unwrap_or("{}");
    if raw.len() > 256 * 1024 {
        return Err(INVALID);
    }
    let data: Value = serde_json::from_str(raw).map_err(|_| INVALID)?;
    if !data.is_object() {
        return Err(INVALID);
    }
    match action {
        "status" | "enable" => return inventory(),
        "releases" => return releases::list(data["page"].as_u64().unwrap_or(1)),
        "install" if r.target.is_empty() => return fresh(&data),
        _ => {}
    }
    let mut inst = Instance::load(&r.target)?;
    if action == "inspect" {
        return inst.inspect();
    }
    if r.revision.as_deref() != Some(&inst.rev()) {
        return Err(STALE);
    }
    if action == "adopt" {
        return inst.adopt();
    }
    if !inst.managed() {
        return Err((409, "请先检查并接管此实例"));
    }
    match action {
        "share443" => inst.commit(nodes::migrate(&inst)?, false),
        "probe" => certs::probe(&data, &inst),
        "logs" => logs(&inst),
        "certbot" | "certs" | "issue" | "self" | "import" | "sync" => {
            certs::handle(&inst, action, &data)
        }
        "share" | "node" => nodes::read(&inst, action, &data),
        "save" | "delete" | "toggle" | "device" => nodes::edit(&mut inst, action, &data),
        "validate" | "install" | "boot" | "start" | "stop" | "restart"
        | "pin" | "uninstall" | "purge" => inst.maintain(action, &data),
        _ => Err(INVALID),
    }
}

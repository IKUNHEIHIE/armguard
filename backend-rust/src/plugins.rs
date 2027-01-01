//! Only a fixed, root-owned worker may process extension requests. The broker
//! handles one socket request per process, including the optional plugin reply.
use crate::{
    checked_site, owners,
    protocol::{Admin, Reply},
    shared_443::SNIPPET,
    trusted, Failure, Result,
};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::OnceLock,
};

const ROOT: &str = "/var/lib/armguard-xray";
const WORKER: &str = "/opt/armguard-v1/plugins/armguard-xray";
const PACKAGE: &str = "/opt/armguard-v1/modules/armguard-xray";
const INSTALLER: &str = "/opt/armguard-v1/modules/install-plugin.sh";
const OFFLINE: Failure = (503, "Xray 管理插件未就绪，请重新安装或检查插件版本");
const FAILED: Failure = (502, "插件安装失败，请检查架构、校验值和维护任务");

pub fn available() -> Value {
    json!({"xray":cfg!(feature="xray") && (Path::new(PACKAGE).is_file() || Path::new(WORKER).is_file())})
}
fn installed() -> bool {
    trusted(Path::new(WORKER)) && Path::new(WORKER).is_file()
}
fn enabled() -> bool {
    Path::new(ROOT).join("enabled").is_file()
}
fn version() -> Result<String> {
    if !installed() {
        return Err(OFFLINE);
    }
    let info = crate::text("/usr/bin/timeout", &["5", WORKER, "--plugin-info"]).ok_or(OFFLINE)?;
    let prefix = format!("armguard-xray 1 {} ", std::env::consts::ARCH);
    info.strip_prefix(&prefix).map(str::to_owned).ok_or(OFFLINE)
}

fn launch(action: &str, r: Option<&Admin>) -> Result<Value> {
    launch_from(WORKER, action, r)
}

fn launch_from(binary: &str, action: &str, r: Option<&Admin>) -> Result<Value> {
    let path = Path::new(binary);
    if !cfg!(feature = "xray") || !trusted(path) || !path.is_file() {
        return Err(OFFLINE);
    }
    let mut child = Command::new(path)
        .arg(action)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| OFFLINE)?;
    if let Some(req) = r {
        let mut input = child.stdin.take().ok_or(OFFLINE)?;
        serde_json::to_writer(&mut input, req).map_err(|_| OFFLINE)?;
        input.flush().map_err(|_| OFFLINE)?;
    }
    drop(child.stdin.take());
    let mut buf = Vec::new();
    child
        .stdout
        .take()
        .ok_or(OFFLINE)?
        .take(8 * 1024 * 1024)
        .read_to_end(&mut buf)
        .map_err(|_| OFFLINE)?;
    if !child.wait().is_ok_and(|s| s.success()) {
        return Err(OFFLINE);
    }
    if r.is_none() {
        return serde_json::from_slice(&buf).map_err(|_| OFFLINE);
    }
    let reply: Reply = serde_json::from_slice(&buf).map_err(|_| OFFLINE)?;
    if reply.code != 0 {
        static REASON: OnceLock<String> = OnceLock::new();
        return Err((reply.code, REASON.get_or_init(|| reply.message)));
    }
    Ok(reply.data)
}
pub fn diagnostic() -> Result<Value> {
    launch("--xray-check", None)
}
pub fn renew() -> Result<()> {
    if !enabled() {
        return Ok(());
    }
    launch("--xray-renew", None).map(|_| ())
}

pub fn prepare_https(mut r: Admin) -> Result<Value> {
    let path = Path::new(SNIPPET);
    if !path.try_exists().map_err(|_| crate::IO)? && !path.is_symlink() {
        checked_site(&r.target, r.revision.as_deref())?;
        if owners()?.lines().all(|l| l.contains("\"nginx\"")) {
            return Ok(Value::Null);
        }
        if !enabled() {
            return Err((409, "443 已被其他服务占用，请先检查端口或启用共享 443"));
        }
    }
    r.op = "prepare_https".into();
    launch("--request", Some(&r))
}

fn maintain(args: &[&str]) -> Result<()> {
    if !trusted(Path::new(INSTALLER)) {
        return Err(OFFLINE);
    }
    if !crate::run("/bin/bash", &[&[INSTALLER][..], args].concat()) {
        return Err(FAILED);
    }
    Ok(())
}

pub fn handle(r: Admin) -> Result<Value> {
    if !cfg!(feature = "xray") {
        return Err(OFFLINE);
    }
    match r.name.as_str() {
        "status" if !enabled() => return Ok(json!({"enabled":false,"instances":[]})),
        "enable" => maintain(&["install"])?,
        // No user-selected paths, scripts or URLs. The offline binary provides
        // a compatible page when the installed worker predates UI protocol 1.
        "plugin_ui" => {
            if !enabled() || !installed() {
                return Err(OFFLINE);
            }
            let binary = match r.target.as_str() {
                "installed" => WORKER,
                "offline" => PACKAGE,
                _ => return Err((400, "无效的插件页面来源")),
            };
            return launch_from(binary, "--plugin-ui", None);
        }
        "plugin_check" => return crate::admin::release_info::plugin_latest(&version()?),
        "plugin_update" => {
            let release = crate::admin::release_info::plugin_latest(&version()?)?;
            if release["newer"] != true
                || release["version"] != r.target
                || release["hash"].as_str() != r.revision.as_deref()
            {
                return Err((409, "插件版本已变化，请重新检查更新"));
            }
            maintain(&["download", &r.target, r.revision.as_deref().ok_or(FAILED)?])?;
            return Ok(json!({"version":version()?}));
        }
        "plugin_remove" => {
            maintain(&["remove"])?;
            return Ok(json!({"enabled":false,"instances":[]}));
        }
        _ => {}
    }
    let mut data = launch("--request", Some(&r))?;
    if matches!(r.name.as_str(), "status" | "enable") {
        data["plugin_version"] = json!(version()?);
    }
    Ok(data)
}

pub fn affected(domain: &str) -> Vec<String> {
    let mut out = vec![];
    let Ok(entries) = fs::read_dir(ROOT) else {
        return out;
    };
    for entry in entries.flatten() {
        if !entry.path().join("managed").is_file() {
            continue;
        }
        let Ok(buf) = fs::read(entry.path().join("metadata")) else {
            continue;
        };
        let Ok(meta) = serde_json::from_slice::<Value>(&buf) else {
            continue;
        };
        if let Some(nodes) = meta["nodes"].as_object() {
            for n in nodes.values() {
                if n["cert"] == format!("acme/{domain}") {
                    out.push(n["name"].as_str().unwrap_or_default().into())
                }
            }
        }
    }
    out
}

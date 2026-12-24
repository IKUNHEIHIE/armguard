//! Administrative actions for the fixed store modules. No user-supplied paths or commands.
use super::{active, ready, run, text, Admin, Result, BAD};
use serde_json::{json, Value};
use std::fs;

#[path = "native_settings.rs"]
mod native;
const MAINTENANCE: &str = "/opt/armguard-v1/modules/install-maintenance.sh";
const BUSY: (u16, &str) = (409, "正在安装或维护应用，请稍后再试");
const STALE: (u16, &str) = (409, "应用状态已变化，请重新打开设置");
const READ: (u16, &str) = (503, "无法读取应用配置，请检查服务状态");
const MIB: u64 = 1024 * 1024;

fn lock() -> Result<fs::File> {
    let file = fs::File::open("/opt/armguard-v1").map_err(|_| READ)?;
    rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| BUSY)?;
    Ok(file)
}

pub(super) fn handle(r: Admin) -> Result<Value> {
    let name = r.name.as_str();
    if !matches!(name, "mariadb" | "pgsql" | "web" | "docker") {
        return Err(BAD);
    }
    let write = r.op == "module_change";
    let _guard = if write { Some(lock()?) } else { None };
    if active("armguard-init.service") {
        return Err(BUSY);
    }
    if !ready(name) {
        return Err(STALE);
    }
    if let Some(unit) = super::lifecycle::native_unit(name) {
        if !write || !matches!(r.scope.as_str(), "check" | "apply") {
            return native::handle(&r, &unit, write);
        }
    }
    if !write {
        return packages(name);
    }
    match r.scope.as_str() {
        "boot" if name == "docker" => {
            let enabled = match r.target.as_str() {
                "on" => true,
                "off" => false,
                _ => return Err(BAD),
            };
            let op = if enabled { "enable" } else { "disable" };
            if !run(
                "/usr/bin/timeout",
                &[
                    "12",
                    "/usr/bin/systemctl",
                    op,
                    "docker.service",
                    "docker.socket",
                ],
            ) || boot() != Some(enabled)
            {
                return Err((
                    409,
                    "未能确认 Docker 自启动配置，请检查 docker.service 和 docker.socket",
                ));
            }
            Ok(json!({"boot":enabled}))
        }
        "check" | "apply" => {
            let version = r.revision.as_deref().unwrap_or_default();
            if r.scope == "apply" {
                let details = packages(name)?;
                if details["version"] != version
                    || !details["versions"]
                        .as_array()
                        .is_some_and(|list| list.iter().any(|v| v["version"] == r.target.as_str()))
                {
                    return Err(STALE);
                }
            } else if !r.target.is_empty() || !version.is_empty() {
                return Err(BAD);
            }
            if !run(
                "/usr/bin/systemd-run",
                &[
                    "--quiet",
                    "--collect",
                    "--unit=armguard-init",
                    "--property=RuntimeMaxSec=1200",
                    "/bin/bash",
                    MAINTENANCE,
                    name,
                    &r.scope,
                    &r.target,
                    version,
                ],
            ) {
                return Err((409, "未能启动维护任务，请刷新后重试"));
            }
            Ok(json!({"running":true}))
        }
        _ => Err(BAD),
    }
}

fn boot() -> Option<bool> {
    let mut enabled = false;
    for unit in ["docker.service", "docker.socket"] {
        let state = text(
            "/usr/bin/systemctl",
            &["show", "-p", "UnitFileState", "--value", unit],
        )?;
        match state.as_str() {
            "enabled" => enabled = true,
            "disabled" => {}
            _ => return None,
        }
    }
    Some(enabled)
}

fn packages(name: &str) -> Result<Value> {
    let summary = text(
        "/usr/bin/timeout",
        &["10", "/bin/bash", MAINTENANCE, name, "info"],
    )
    .ok_or(READ)?;
    let mut lines = summary.lines();
    let header = lines.next().ok_or(READ)?;
    let (package, version) = header.split_once(' ').unwrap_or(("", "非 APT 安装"));
    let versions: Vec<_> = lines
        .filter_map(|line| {
            let (kind, value) = line.split_once(' ')?;
            Some(json!({"kind":kind,"version":value}))
        })
        .collect();
    let startup = if name == "docker" { boot() } else { None };
    Ok(json!({"package":package,"version":version,"versions":versions,"boot":startup}))
}

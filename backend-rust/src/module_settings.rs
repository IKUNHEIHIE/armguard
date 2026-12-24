//! Administrative actions for the fixed store modules. No user-supplied paths or commands.
use super::{active, ready, run, text, Admin, Result, BAD};
use serde_json::{json, Value};
use std::{fs, path::Path};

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
    if !matches!(
        name,
        "mariadb" | "pgsql" | "mysql" | "postgres" | "web" | "docker"
    ) {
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
    if matches!(name, "mysql" | "postgres") {
        return database(&r, write);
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

struct Engine {
    id: String,
    image: String,
    limit: u64,
    swap: i64,
    used: Option<u64>,
}
fn inspect(name: &str) -> Result<Engine> {
    let format=format!("{}|{}",crate::engine_status::FORMAT,
        "{{.Id}}|{{.Config.Image}}|{{.HostConfig.Memory}}|{{.HostConfig.MemorySwap}}|{{.State.Pid}}");
    let result = text(
        "/usr/bin/timeout",
        &[
            "4",
            "/usr/bin/docker",
            "inspect",
            "--format",
            &format,
            &format!("ag-engine-{name}"),
        ],
    )
    .ok_or(READ)?;
    let parts: Vec<_> = result.split('|').collect();
    let [status, id, image, limit, swap, pid] = parts.as_slice() else {
        return Err(READ);
    };
    if !crate::engine_status::matches(name, status)
        || id.len() != 64
        || !id.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(STALE);
    }
    let pid = pid.parse::<u32>().map_err(|_| READ)?;
    let used = fs::read_to_string(format!("/proc/{pid}/cgroup"))
        .ok()
        .and_then(|s| {
            let group = s.lines().find_map(|line| line.strip_prefix("0::/"))?;
            if !group.contains(*id) || group.contains("..") || group.starts_with('/') {
                return None;
            }
            let file = Path::new("/sys/fs/cgroup")
                .join(group)
                .join("memory.current");
            fs::read_to_string(file).ok()?.trim().parse::<u64>().ok()
        });
    Ok(Engine {
        id: id.to_string(),
        image: image.to_string(),
        limit: limit.parse().map_err(|_| READ)?,
        swap: swap.parse().map_err(|_| READ)?,
        used,
    })
}
fn minimum(name: &str) -> u64 {
    if name == "mysql" {
        384
    } else {
        128
    }
}
fn target_limit(name: &str, raw: &str, engine: &Engine) -> Result<u64> {
    let mib = raw.parse::<u64>().map_err(|_| BAD)?;
    if !(minimum(name)..=65536).contains(&mib) {
        return Err((400, "内存上限超出可设置范围"));
    }
    let bytes = mib * MIB;
    if (engine.limit == 0 || bytes < engine.limit)
        && engine
            .used
            .is_none_or(|used| used.saturating_add(64 * MIB) > bytes)
    {
        return Err((
            409,
            "无法安全调低上限，请确认内存用量，并至少保留 64 MiB 余量",
        ));
    }
    Ok(bytes)
}
fn database(r: &Admin, write: bool) -> Result<Value> {
    let name = &r.name;
    let mut engine = inspect(name)?;
    if write {
        if r.scope != "memory" {
            return Err(BAD);
        }
        if r.revision != Some(format!("{}:{}", engine.id, engine.limit)) {
            return Err(STALE);
        }
        let limit = target_limit(name, &r.target, &engine)?;
        // Preserve an unlimited or custom swap allowance and follow Docker's default 2:1 ratio.
        let swap = match engine.swap {
            -1 => -1,
            n if n == 0 || n as u64 == engine.limit.saturating_mul(2) => (limit * 2) as i64,
            n => (n.saturating_sub(engine.limit as i64))
                .max(0)
                .saturating_add(limit as i64),
        };
        if !run(
            "/usr/bin/timeout",
            &[
                "10",
                "/usr/bin/docker",
                "update",
                "--memory",
                &limit.to_string(),
                "--memory-swap",
                &swap.to_string(),
                &engine.id,
            ],
        ) {
            return Err((409, "Docker 未能修改内存上限，请重新打开设置核对"));
        }
        let updated = inspect(name)?;
        if updated.id != engine.id || updated.limit != limit {
            return Err(STALE);
        }
        engine = updated;
    }
    Ok(
        json!({"version":engine.image,"memory":engine.limit/MIB,"used":engine.used.map(|v|v.div_ceil(MIB)),
        "minimum":minimum(name),"revision":format!("{}:{}",engine.id,engine.limit)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_bounds_and_headroom() {
        let mut e = Engine {
            id: String::new(),
            image: String::new(),
            limit: 512 * MIB,
            swap: 0,
            used: Some(330 * MIB),
        };
        assert!(target_limit("mysql", "384", &e).is_err());
        assert_eq!(target_limit("mysql", "416", &e).unwrap(), 416 * MIB);
        assert!(target_limit("mysql", "18446744073709551615", &e).is_err());
        e.used = None;
        assert!(target_limit("postgres", "256", &e).is_err());
        assert!(target_limit("mysql", "768", &e).is_ok());
    }
}

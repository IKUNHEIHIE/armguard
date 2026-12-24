//! Report installation separately from availability. Never adopt unrelated containers.
use super::{active, run, text, Result, BAD};
use serde_json::{json, Value};
use std::{fs, path::Path};

const READY: &str = "ready";
const DOWN: &str = "stopped";
const BROKEN: &str = "repair";

fn engine_state(name: &str, value: &str) -> &'static str {
    if crate::engine_status::matches(name, value) {
        return READY;
    }
    if let Some(rest) = value.strip_prefix("false ") {
        if crate::engine_status::matches(name, &format!("true {rest}")) {
            return DOWN;
        }
    }
    BROKEN
}

fn system_state(name: &str) -> &'static str {
    let (bin, unit, managed) = match name {
        "web" => (
            "/usr/sbin/nginx",
            "nginx.service",
            Path::new(crate::POLICY).is_file()
                && Path::new("/etc/nginx/sites-enabled/zz-armguard-sites").is_file()
                && active("armguard-web.socket"),
        ),
        "docker" => (
            "/usr/bin/docker",
            "docker.service",
            active("armguard-ops.socket")
                && Path::new("/etc/systemd/system/armguard-inventory.service").is_file(),
        ),
        _ => return BROKEN,
    };
    if !Path::new(bin).is_file() {
        return if managed { BROKEN } else { "missing" };
    }
    if !managed {
        return "setup";
    }
    if active(unit) {
        READY
    } else {
        DOWN
    }
}

pub(super) fn native_unit(name: &str) -> Option<String> {
    if !matches!(name, "mariadb" | "pgsql") {
        return None;
    }
    let unit = fs::read_to_string(format!("/etc/armguard-native/{name}")).ok()?;
    let unit = unit.trim();
    let valid = match name {
        "mariadb" => unit == "mariadb.service",
        "pgsql" => unit
            .strip_prefix("postgresql@")?
            .strip_suffix("-main.service")?
            .parse::<u8>()
            .is_ok_and(|v| v >= 16),
        _ => false,
    };
    valid.then(|| unit.to_owned())
}
fn native_state(name: &str) -> &'static str {
    if let Some(unit) = native_unit(name) {
        if !active("armguard-ops.socket") {
            return BROKEN;
        }
        if active(&unit) {
            READY
        } else {
            DOWN
        }
    } else if Path::new(&format!("/etc/armguard-native/{name}.pending")).exists() {
        BROKEN
    } else if (name == "mariadb"
        && (Path::new("/var/lib/mysql").exists() || Path::new("/usr/sbin/mysqld").exists()))
        || (name == "pgsql" && Path::new("/var/lib/postgresql").exists())
    {
        "external"
    } else {
        "missing"
    }
}

fn database(name: &str, docker: &str) -> &'static str {
    if !Path::new(&format!("/etc/armguard-v1/engines/{name}")).is_file() {
        return "missing";
    }
    if docker != READY {
        return "dependency";
    }
    text(
        "/usr/bin/timeout",
        &[
            "3",
            "/usr/bin/docker",
            "inspect",
            "--format",
            crate::engine_status::FORMAT,
            &format!("ag-engine-{name}"),
        ],
    )
    .map(|s| engine_state(name, &s))
    .unwrap_or(BROKEN)
}

pub(crate) fn ready(name: &str) -> bool {
    match name {
        "mariadb" | "pgsql" => native_state(name) == READY,
        "mysql" | "postgres" => database(name, system_state("docker")) == READY,
        _ => system_state(name) == READY,
    }
}

pub(super) fn progress() -> Value {
    let running = active("armguard-init.service");
    let last = fs::read_to_string("/run/armguard-init.result").unwrap_or_default();
    json!({"running":running,"last":last.trim()})
}

pub(super) fn inventory() -> Value {
    let mut data = progress();
    let docker = system_state("docker");
    let mut states = json!({});
    for (name, state) in [
        ("web", system_state("web")),
        ("docker", docker),
        ("mariadb", native_state("mariadb")),
        ("pgsql", native_state("pgsql")),
        ("mysql", database("mysql", docker)),
        ("postgres", database("postgres", docker)),
    ] {
        data[name] = json!(state == READY);
        states[name] = json!(state);
    }
    data["states"] = states;
    data["panel"] = fs::read(crate::POLICY)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .map(|v| v["panel"].clone())
        .unwrap_or(Value::Null);
    data
}

pub(super) fn service(name: &str, op: &str) -> Result<Value> {
    if active("armguard-init.service") {
        return Err((409, "应用维护中，请稍后重试"));
    }
    let ok = match (name, op) {
        ("web" | "docker", "start") => {
            if system_state(name) != DOWN {
                return Err((409, "应用状态已变化，请刷新"));
            }
            if name == "web" && !crate::validated() {
                return Err((409, "Nginx 配置检查失败，请修复后再启动"));
            }
            let unit = if name == "web" {
                "nginx.service"
            } else {
                "docker.service"
            };
            run(
                "/usr/bin/timeout",
                &["16", "/usr/bin/systemctl", "start", unit],
            )
        }
        ("mariadb" | "pgsql", "start" | "stop" | "restart") => {
            let unit = native_unit(name).ok_or((409, "请先安装原生数据库"))?;
            let file = fs::File::open(format!("/var/lib/armguard-ops/{name}.lock")).ok();
            if let Some(f) = file.as_ref() {
                rustix::fs::flock(f, rustix::fs::FlockOperation::NonBlockingLockExclusive)
                    .map_err(|_| (409, "数据库正在执行其他任务，请稍后重试"))?;
            }
            if !run("/usr/bin/timeout", &["32", "/usr/bin/systemctl", op, &unit])
                || active(&unit) != (op != "stop")
            {
                return Err((409, "数据库服务操作失败，请检查系统日志"));
            }
            return Ok(json!({"ready":op!="stop"}));
        }
        ("mysql" | "postgres", "start" | "restart") => {
            let container = format!("ag-engine-{name}");
            let fmt = format!("{{{{.Id}}}}|{}", crate::engine_status::FORMAT);
            let record = text(
                "/usr/bin/timeout",
                &[
                    "3",
                    "/usr/bin/docker",
                    "inspect",
                    "--format",
                    &fmt,
                    &container,
                ],
            )
            .ok_or((409, "请先启动 Docker 并检查托管容器"))?;
            let (id, status) = record.split_once('|').ok_or(BAD)?;
            if !Path::new(&format!("/etc/armguard-v1/engines/{name}")).is_file()
                || id.len() != 64
                || !id.bytes().all(|b| b.is_ascii_hexdigit())
                || engine_state(name, status) != if op == "start" { DOWN } else { READY }
            {
                return Err((409, "托管数据库状态已变化，请刷新"));
            }
            let file = fs::File::open(format!("/var/lib/armguard-ops/{name}.lock")).ok();
            if let Some(f) = file.as_ref() {
                rustix::fs::flock(f, rustix::fs::FlockOperation::NonBlockingLockExclusive)
                    .map_err(|_| (409, "数据库正在执行其他任务，请稍后重试"))?;
            }
            run("/usr/bin/timeout", &["32", "/usr/bin/docker", op, id])
        }
        _ => return Err(BAD),
    };
    if !ok || !ready(name) {
        return Err((409, "服务未就绪，请检查服务日志后刷新"));
    }
    Ok(json!({"ready":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stopped_is_not_missing_or_foreign() {
        let status = "false engine-mysql /etc/armguard-v1/engines/mysql";
        assert_eq!(engine_state("mysql", status), DOWN);
        assert_eq!(engine_state("postgres", status), BROKEN);
        assert_eq!(engine_state("mysql", "false other"), BROKEN);
        assert_eq!(
            engine_state("mysql", &status.replace("false", "true")),
            READY
        );
    }
}

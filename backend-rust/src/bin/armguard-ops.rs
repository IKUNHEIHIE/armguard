//! Socket-activated broker. Only accepts typed operations. Compose inputs are normalized before invoking Docker.
#![forbid(unsafe_code)]
#[path = "../ops/database.rs"]
mod database;
#[path = "../ops/docker.rs"]
mod docker;
#[path = "../engine_status.rs"]
mod engine_status;
#[path = "../ops_protocol.rs"]
mod protocol;
#[path = "../select.rs"]
mod select;
#[path = "../vault.rs"]
mod vault;
use protocol::{Reply, Request};
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, Read},
    process::{Command, Stdio},
};

type Failure = (u16, &'static str);
type Result<T> = std::result::Result<T, Failure>;
const BAD: Failure = (400, "请检查名称、镜像、端口和操作参数");
const IO: Failure = (500, "服务文件读写失败，请检查存储和权限");
const ENGINE: Failure = (503, "无法连接 Docker 服务或托管的数据库引擎");
const EXISTS: Failure = (409, "目标已存在，请使用其他名称");
const MISSING: Failure = (404, "未找到对应的托管资源");
const BUSY: Failure = (409, "该服务有另一项操作正在执行");

fn cli() -> Command {
    let mut cmd = Command::new("/usr/bin/timeout");
    cmd.args(["-k", "5", "210", "/usr/bin/docker"])
        .stdin(Stdio::null());
    cmd
}
fn output(args: &[&str]) -> Result<String> {
    let data = cli().args(args).output().map_err(|_| ENGINE)?;
    if !data.status.success() {
        return Err(ENGINE);
    }
    Ok(String::from_utf8_lossy(&data.stdout).trim().to_string())
}
fn perform(args: &[&str], err: Failure) -> Result<()> {
    let ok = cli()
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| ENGINE)?
        .success();
    if !ok {
        return Err(err);
    }
    Ok(())
}
const MAX_DATA: usize = 16 * 1024 * 1024;
fn handle(raw: &mut Vec<u8>) -> Result<Value> {
    use std::io::BufRead;
    let mut data = Vec::new();
    let mut input = io::stdin().lock();
    (&mut input)
        .take(72 * 1024)
        .read_until(b'\n', &mut data)
        .map_err(|_| BAD)?;
    if data.len() >= 72 * 1024 {
        return Err(BAD);
    }
    let req: Request = serde_json::from_slice(&data).map_err(|_| BAD)?;
    // Stream protocol only. This action is deliberately absent from the HTTP allowlist.
    if req.engine == "docker" && req.action == "shell" {
        let id = req
            .id
            .as_deref()
            .filter(|v| v.len() == 64 && v.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or(BAD)?;
        docker::shell(id, &mut input)?;
        std::process::exit(0)
    }
    // Internal status probe. The caller may hold the engine lock during a restart.
    if req.action == "parameters" {
        return database::parameters(&req.engine);
    }
    if !req.valid() {
        return Err(BAD);
    }
    let is_db = matches!(
        req.engine.as_str(),
        "mariadb" | "pgsql" | "mysql" | "postgres"
    );
    let scope = if is_db { req.engine.as_str() } else { "docker" };
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(format!("{scope}.lock"))
        .map_err(|_| IO)?;
    if !matches!(req.action.as_str(), "list" | "logs" | "stats" | "tables") {
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .map_err(|_| BUSY)?;
    }
    if is_db {
        let mut payload = Vec::new();
        if req.action == "upload" {
            input
                .take((MAX_DATA + 1) as u64)
                .read_to_end(&mut payload)
                .map_err(|_| BAD)?;
            if payload.is_empty() || payload.len() > MAX_DATA {
                return Err(BAD);
            }
        }
        database::execute(&req, &payload, raw)
    } else {
        docker::execute(&req)
    }
}
fn main() {
    use std::io::Write;
    let mut raw = Vec::new();
    let reply = match handle(&mut raw) {
        Ok(data) => Reply {
            code: 0,
            message: "ok".into(),
            data,
        },
        Err((code, message)) => Reply {
            code,
            message: message.into(),
            data: Value::Null,
        },
    };
    let mut out = io::stdout().lock();
    if serde_json::to_writer(&mut out, &reply).is_ok() && reply.code == 0 && !raw.is_empty() {
        let _ = out.write_all(b"\n").and_then(|_| out.write_all(&raw));
    }
}

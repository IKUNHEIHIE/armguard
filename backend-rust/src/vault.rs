//! A server-managed rclone crypt remote. Clients cannot choose a URL, bucket,
//! credentials, command line flags or a destination on the host.
#[allow(unused_imports)]
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
type Result<T> = std::result::Result<T, &'static str>;
const OFF: &str = "请先配置名为 vault 的 rclone 加密存储";
const IO: &str = "异地存储不可用，请检查权限、空间或网络";
const CHECK: &str = "异地备份校验失败";
fn config() -> PathBuf {
    std::env::var_os("ARMGUARD_VAULT_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/etc/armguard-vault.conf"))
}
pub fn ready() -> bool {
    let Ok(s) = fs::read_to_string(config()) else {
        return false;
    };
    let mut inside = false;
    for line in s.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == "[vault]"
        }
        if inside
            && line
                .split_once('=')
                .is_some_and(|(k, v)| k.trim() == "type" && v.trim() == "crypt")
        {
            return Path::new("/usr/bin/rclone").is_file();
        }
    }
    false
}
fn run(args: &[&str]) -> Result<Vec<u8>> {
    if !ready() {
        return Err(OFF);
    }
    let data = Command::new("/usr/bin/timeout")
        .args(["-k", "3", "100", "/usr/bin/rclone", "--config"])
        .arg(config())
        .args([
            "--retries",
            "1",
            "--low-level-retries",
            "2",
            "--contimeout",
            "8s",
            "--timeout",
            "25s",
            "--transfers",
            "1",
            "--checkers",
            "2",
            "--s3-upload-concurrency",
            "1",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| IO)?;
    if !data.status.success() {
        return Err(IO);
    }
    Ok(data.stdout)
}
fn hash(path: &Path) -> Result<String> {
    let mut h = Sha256::new();
    if io::copy(&mut fs::File::open(path).map_err(|_| IO)?, &mut h).map_err(|_| IO)? == 0 {
        return Err(CHECK);
    }
    Ok(format!("{:x}", h.finalize()))
}
pub fn valid_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}
fn remote(engine: &str, name: &str, id: &str) -> Result<String> {
    if !valid_id(id)
        || name.is_empty()
        || name.len() > 200
        || name.starts_with('.')
        || name.ends_with('.')
        || name.contains("..")
        || !name.bytes().all(|b| {
            b.is_ascii_alphanumeric() || b"_-".contains(&b) || (engine == "site" && b == b'.')
        })
    {
        return Err(CHECK);
    }
    Ok(format!("vault:armguard-v1/{engine}/{name}/{id}"))
}
pub fn upload(path: &Path, engine: &str, name: &str) -> Result<()> {
    let id = hash(path)?;
    let target = remote(engine, name, &id)?;
    run(&[
        "copyto",
        "--immutable",
        "--size-only",
        path.to_str().ok_or(IO)?,
        &target,
    ])?;
    // Read back through the decrypting remote before allowing any local pruning.
    let temp = path.with_extension("verify");
    let check = download(&temp, engine, name, &id);
    let _ = fs::remove_file(&temp);
    check
}
pub fn download(temp: &Path, engine: &str, name: &str, id: &str) -> Result<()> {
    let source = remote(engine, name, id)?;
    let result = (|| {
        run(&[
            "copyto",
            "--ignore-times",
            &source,
            temp.to_str().ok_or(IO)?,
        ])?;
        if hash(temp)? != id {
            return Err(CHECK);
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}
#[allow(dead_code)] // Listing is only used in the panel binary.
pub fn list() -> Result<Value> {
    if !ready() {
        return Ok(json!({"ready":false,"list":[]}));
    }
    let data = run(&[
        "lsjson",
        "--recursive",
        "--max-depth",
        "4",
        "--files-only",
        "vault:armguard-v1",
    ])?;
    let files: Vec<Value> = serde_json::from_slice(&data).map_err(|_| IO)?;
    let mut list = vec![];
    for file in files {
        let Some(path) = file["Path"].as_str() else {
            continue;
        };
        let parts: Vec<_> = path.split('/').collect();
        if let [engine, name, id] = parts.as_slice() {
            if matches!(
                *engine,
                "panel" | "site" | "sqlite" | "mariadb" | "pgsql" | "mysql" | "postgres"
            ) && remote(engine, name, id).is_ok()
            {
                list.push(json!({"engine":engine,"name":name,"id":id,"size":file["Size"],"date":file["ModTime"]}));
            }
        }
    }
    list.sort_by(|a, b| b["date"].as_str().cmp(&a["date"].as_str()));
    list.truncate(100);
    Ok(json!({"ready":true,"list":list}))
}

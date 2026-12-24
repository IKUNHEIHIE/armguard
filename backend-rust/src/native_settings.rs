//! Only panel-owned overrides are writable. Never expose the server's full config.
use super::super::system_files::Dir;
use super::{packages, run, text, Admin, Result, BAD, BUSY, MIB, READ, STALE};
use rustix::fs::{openat2, Mode, OFlags, ResolveFlags, CWD};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};

const INVALID: (u16, &str) = (
    400,
    "请保留全部指定参数及单位，使用范围内的整数。只支持独立的 # 注释行",
);
const LIMIT: (u16, &str) = (
    400,
    "内存上限需为 0 或 192 至 65536 MiB，且至少比缓冲区多 96 MiB",
);
const CONFLICT: (u16, &str) = (409, "配置或用量已变化，请刷新后重试");
const MEM: (u16, &str) = (
    409,
    "无法确认内存限制生效，请检查主机的 cgroup v2 支持和 systemd 设置",
);
const SAVE: (u16, &str) = (500, "无法保存配置，请检查磁盘和托管配置文件权限");
const MAX: usize = 8192;

type Field = (&'static str, &'static str, &'static str, u64, u64);
const MARIA: [Field; 4] = [
    ("innodb_buffer_pool_size", "InnoDB 缓冲池", "M", 16, 32768),
    ("max_connections", "最大连接数", "", 10, 1000),
    ("max_allowed_packet", "最大数据包", "M", 1, 256),
    ("wait_timeout", "空闲连接超时", "", 10, 86400),
];
const PG: [Field; 4] = [
    ("shared_buffers", "共享缓冲区", "MB", 16, 32768),
    ("max_connections", "最大连接数", "", 10, 1000),
    ("work_mem", "单次排序或哈希内存", "MB", 1, 256),
    ("maintenance_work_mem", "维护操作内存", "MB", 1, 1024),
];
fn fields(maria: bool) -> &'static [Field; 4] {
    if maria {
        &MARIA
    } else {
        &PG
    }
}

// Match the native file syntax, including the mandatory MariaDB section.
// The same parser is used for edits and previously saved revisions.
fn parse(maria: bool, raw: &str) -> Result<[u64; 4]> {
    if raw.len() > MAX
        || raw
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return Err(INVALID);
    }
    let mut lines = raw
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'));
    if maria && lines.next() != Some("[mariadbd]") {
        return Err(INVALID);
    }
    let mut result = [0; 4];
    for line in lines {
        let (key, value) = line.split_once('=').ok_or(INVALID)?;
        let (i, (_, _, unit, min, max)) = fields(maria)
            .iter()
            .enumerate()
            .find(|(_, f)| f.0 == key.trim())
            .ok_or(INVALID)?;
        let digits = value.trim().strip_suffix(*unit).ok_or(INVALID)?;
        let n = digits.parse::<u64>().map_err(|_| INVALID)?;
        if result[i] != 0 || !(*min..=*max).contains(&n) || digits != n.to_string() {
            return Err(INVALID);
        }
        result[i] = n;
    }
    if result.contains(&0) {
        return Err(INVALID);
    }
    Ok(result)
}
fn effective(maria: bool) -> Result<[u64; 4]> {
    use std::{net::Shutdown, os::unix::net::UnixStream, time::Duration};
    let mut socket = UnixStream::connect("/run/armguard-ops.sock").map_err(|_| READ)?;
    socket
        .set_read_timeout(Some(Duration::from_secs(9)))
        .map_err(|_| READ)?;
    let probe = json!({"engine":if maria{"mariadb"}else{"pgsql"},"action":"parameters"});
    writeln!(socket, "{probe}").map_err(|_| READ)?;
    socket.shutdown(Shutdown::Write).map_err(|_| READ)?;
    let reply: Value = serde_json::from_reader(socket.take(4096)).map_err(|_| READ)?;
    serde_json::from_value(reply["data"].clone())
        .map_err(|_| (503, "数据库未响应，请检查服务与本机管理账号"))
}
fn template(maria: bool, values: [u64; 4]) -> String {
    let mut s = if maria {
        "[mariadbd]\n".to_owned()
    } else {
        String::new()
    };
    for ((key, _, suffix, _, _), n) in fields(maria).iter().zip(values) {
        s.push_str(&format!("{key} = {n}{suffix}\n"));
    }
    s
}
fn read(path: &Path) -> Result<Option<String>> {
    let fd = match openat2(
        CWD,
        path,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    ) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(_) => return Err(READ),
    };
    let file = fs::File::from(fd);
    if !file.metadata().map_err(|_| READ)?.is_file() {
        return Err(READ);
    }
    let mut text = String::new();
    file.take((MAX * 3 + 1) as u64)
        .read_to_string(&mut text)
        .map_err(|_| READ)?;
    if text.len() > MAX * 3 {
        return Err(READ);
    }
    Ok(Some(text))
}
fn replace(path: &Path, value: Option<&str>, mode: u32) -> Result<()> {
    let parent = path.parent().ok_or(SAVE)?;
    // Only create a missing unit drop-in directory under the system manager.
    if !parent.exists() {
        if value.is_none() {
            return Ok(());
        }
        if parent.parent() != Some(Path::new("/etc/systemd/system")) {
            return Err(SAVE);
        }
        fs::create_dir(parent).map_err(|_| SAVE)?;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o755)).map_err(|_| SAVE)?;
    }
    let dir = Dir::open(parent.to_str().ok_or(SAVE)?)?;
    let path = dir.path().join(path.file_name().ok_or(SAVE)?);
    let Some(value) = value else {
        return match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            _ => Err(SAVE),
        };
    };
    let tmp = dir
        .path()
        .join(format!(".armguard-{}.tmp", crate::revision()?));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|_| SAVE)?;
    let saved = file
        .write_all(value.as_bytes())
        .and_then(|_| file.set_permissions(fs::Permissions::from_mode(mode)))
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::rename(&tmp, path));
    if saved.is_err() {
        let _ = fs::remove_file(tmp);
    }
    saved.map_err(|_| SAVE)
}
fn memory(unit: &str) -> (Option<u64>, Option<u64>) {
    let Some(group) = text(
        "/usr/bin/systemctl",
        &["show", "-p", "ControlGroup", "--value", unit],
    ) else {
        return (None, None);
    };
    if !group.starts_with('/') || group.contains("..") || group.len() < 2 {
        return (None, None);
    }
    let dir = Path::new("/sys/fs/cgroup").join(group.trim_start_matches('/'));
    let read = |p: &str| {
        fs::read_to_string(dir.join(p))
            .ok()
            .map(|v| v.trim().to_string())
    };
    let used = read("memory.current")
        .and_then(|s| s.parse::<u64>().ok())
        .map(|v| v.div_ceil(MIB));
    let cap = read("memory.max").and_then(|s| {
        if s == "max" {
            Some(0)
        } else {
            s.parse::<u64>().ok().map(|v| v.div_ceil(MIB))
        }
    });
    (used, cap)
}
fn limit(n: u64, buffer: u64, used: Option<u64>, current: Option<u64>) -> Result<()> {
    if n == 0 {
        return Ok(());
    }
    if !(192..=65536).contains(&n) || n < buffer + 96 {
        return Err(LIMIT);
    }
    let old = current.ok_or(MEM)?;
    if (old == 0 || n < old) && used.is_none_or(|m| m + 64 > n) {
        return Err((409, "降低上限时需为当前用量保留至少 64 MiB 余量"));
    }
    Ok(())
}
fn restart(unit: &str) -> bool {
    run(
        "/usr/bin/timeout",
        &["12", "/usr/bin/systemctl", "daemon-reload"],
    ) && run(
        "/usr/bin/timeout",
        &["50", "/usr/bin/systemctl", "restart", unit],
    )
}

fn dropin(n: u64) -> String {
    format!("[Service]\nMemoryMax={n}M\n")
}
fn lock_file(path: &Path) -> Result<Option<fs::File>> {
    let f = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        _ => return Err(BUSY),
    };
    rustix::fs::flock(&f, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| BUSY)?;
    Ok(Some(f))
}
pub(super) fn handle(r: &Admin, unit: &str, write: bool) -> Result<Value> {
    let maria = r.name == "mariadb";
    let config = if maria {
        "/etc/mysql/mariadb.conf.d/99-armguard.cnf".to_owned()
    } else {
        let major = unit
            .strip_prefix("postgresql@")
            .and_then(|s| s.strip_suffix("-main.service"))
            .ok_or(BAD)?;
        format!("/etc/postgresql/{major}/main/conf.d/99-armguard.conf")
    };
    let path = Path::new(&config);
    let drop_path = format!("/etc/systemd/system/{unit}.d/90-armguard-memory.conf");
    let cap_path = Path::new(&drop_path);
    let snapshot = format!("/etc/armguard-native/{}.previous", r.name);
    let backup = Path::new(&snapshot);
    let _guard = if write {
        lock_file(Path::new(&format!("/var/lib/armguard-ops/{}.lock", r.name)))?
    } else {
        None
    };
    let _install = if write {
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open("/run/armguard-v1-activate.lock")
            .map_err(|_| BUSY)?;
        rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .map_err(|_| BUSY)?;
        Some(file)
    } else {
        None
    };
    let previous = read(backup)?;
    let existing = read(path)?;
    let before = effective(maria)?;
    let raw = existing.clone().unwrap_or_else(|| template(maria, before));
    let (used, current) = memory(unit);
    let old_limit = read(cap_path)?;
    let managed = match old_limit.as_deref() {
        None => 0,
        Some(s) => {
            let n = s
                .strip_prefix("[Service]\nMemoryMax=")
                .and_then(|v| v.strip_suffix("M\n"))
                .and_then(|v| v.parse::<u64>().ok())
                .ok_or(CONFLICT)?;
            if s != dropin(n) {
                return Err(CONFLICT);
            }
            n
        }
    };
    let state = serde_json::to_string(&(existing.as_ref(), managed, before)).map_err(|_| SAVE)?;
    let revision = format!(
        "{:x}",
        Sha256::digest(format!("{unit}:{state}:{current:?}:{previous:?}"))
    );
    if !write {
        let mut data = packages(&r.name)?;
        let form: Vec<_> = fields(maria)
            .iter()
            .zip(before)
            .map(|((key, label, suffix, min, max), value)| {
                json!({
                    "key":key,"label":label,"suffix":suffix,"min":min,"max":max,"value":value
                })
            })
            .collect();
        data["native"] = json!(true);
        data["unit"] = json!(unit);
        data["port"] = json!(if maria { 3306 } else { 5432 });
        data["tuning"] = json!({"path":config,"raw":raw,"fields":form,"previous":previous.is_some(),"cap":current,"custom":existing.is_some()});
        data["used"] = json!(used);
        data["memory"] = json!(managed);
        data["revision"] = json!(revision);
        return Ok(data);
    }
    if r.revision.as_deref() != Some(revision.as_str()) {
        return Err(STALE);
    }
    let (new, cap, expected) = match r.scope.as_str() {
        "config" => {
            let raw = r.content.as_deref().ok_or(INVALID)?.replace("\r\n", "\n");
            let values = parse(maria, &raw)?;
            let cap = r.target.parse::<u64>().map_err(|_| LIMIT)?;
            (Some(raw), cap, values)
        }
        "revert" => {
            let (saved, cap, values): (Option<String>, u64, [u64; 4]) =
                serde_json::from_str(previous.as_deref().ok_or(STALE)?).map_err(|_| READ)?;
            let values = if let Some(ref txt) = saved {
                parse(maria, txt)?
            } else {
                values
            };
            (saved, cap, values)
        }
        _ => return Err(BAD),
    };
    limit(cap, expected[0], used, current)?;
    if cap == 0
        && managed == 0
        && current.is_some_and(|c| c > 0 && c < expected[0].saturating_add(96))
    {
        return Err(LIMIT);
    }
    if new == existing && cap == managed && expected == before {
        return Err((409, "设置没有变化"));
    }
    if read(path)? != existing || read(cap_path)? != old_limit {
        return Err(CONFLICT);
    }
    if new != existing {
        replace(path, new.as_deref(), 0o644)?;
    }
    let apply = || -> Result<()> {
        if cap != managed {
            replace(cap_path, (cap > 0).then(|| dropin(cap)).as_deref(), 0o644)?;
        }
        if !restart(unit) || effective(maria)? != expected {
            return Err(READ);
        }
        let actual = memory(unit).1;
        if cap > 0 && actual != Some(cap) || cap == 0 && managed > 0 && actual == Some(managed) {
            return Err(MEM);
        }
        replace(backup, Some(&state), 0o600)
    };
    if let Err(error) = apply() {
        let a = if new != existing {
            replace(path, existing.as_deref(), 0o644)
        } else {
            Ok(())
        };
        let b = if cap != managed {
            replace(cap_path, old_limit.as_deref(), 0o644)
        } else {
            Ok(())
        };
        if a.is_err()
            || b.is_err()
            || !restart(unit)
            || effective(maria).ok() != Some(before)
            || memory(unit).1 != current
        {
            return Err((500, "未能确认回退成功，请检查服务日志与托管配置文件"));
        }
        return Err(if error == MEM {
            (409, "内存上限未生效，已恢复原设置，请检查 cgroup v2")
        } else {
            (409, "新设置未生效，已恢复原设置，请检查参数及其他配置覆盖")
        });
    }
    Ok(json!({"ready":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_and_reject_directives() {
        for maria in [true, false] {
            let values = [64, 30, 16, 600];
            let config = template(maria, values);
            assert_eq!(parse(maria, &config).unwrap(), values);
            for invalid in [
                "max_connections=20",
                "!include /etc/file",
                "shared_preload_libraries=test",
                "bind-address=0.0.0.0",
            ] {
                assert!(parse(maria, &format!("{config}{invalid}")).is_err());
            }
            assert!(parse(maria, &config.replace("30", "0")).is_err());
        }
    }
    #[test]
    fn check_buffer_and_live_use() {
        assert!(limit(0, 64, None, None).is_ok());
        assert!(limit(192, 128, Some(45), Some(0)).is_err());
        assert!(limit(256, 64, Some(195), Some(512)).is_err());
        assert!(limit(256, 64, Some(110), Some(0)).is_ok());
    }
}

//! System toolbox for root-managed host configuration:
//! DNS, Swap, Timezone, System Password, RAM Disk (tmpfs), /etc/hosts, and APT Mirrors.
use super::{active, failure, run, text, Result, BAD};
use crate::protocol::Admin;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const BACKUP_DIR: &str = "/etc/armguard-v1/toolbox";
const RESOLVED_DROPIN_DIR: &str = "/etc/systemd/resolved.conf.d";
const RESOLVED_DROPIN: &str = "/etc/systemd/resolved.conf.d/armguard-dns.conf";
const SWAP_PATH: &str = "/swapfile";
const SWAP_MARKER: &str = "# armguard-swap";
const RAMDISK_MARKER: &str = "# armguard-ramdisk";
const MAX_HOSTS_BYTES: usize = 256 * 1024;

pub(super) fn handle(r: Admin) -> Result<Value> {
    match (r.scope.as_str(), r.name.as_str()) {
        ("overview", "read") => overview(),
        ("dns", "read") => dns_read(),
        ("dns", "save") => dns_save(r.content.as_deref().unwrap_or("")),
        ("dns", "restore") => dns_restore(),
        ("dns", "test") => dns_test(&r.target),
        ("swap", "read") => swap_read(),
        ("swap", "set") => swap_set(r.content.as_deref().unwrap_or("")),
        ("tz", "read") => tz_read(),
        ("tz", "set") => tz_set(&r.target),
        ("tz", "ntp") => tz_ntp(&r.target),
        ("passwd", "read") => passwd_read(),
        ("passwd", "set") => passwd_set(&r.target, r.content.as_deref().unwrap_or("")),
        ("ramdisk", "read") => ramdisk_read(),
        ("ramdisk", "add") => ramdisk_add(r.content.as_deref().unwrap_or("")),
        ("ramdisk", "remove") => ramdisk_remove(&r.target),
        ("hosts", "read") => hosts_read(),
        ("hosts", "save") => hosts_save(r.content.as_deref().unwrap_or(""), r.revision.as_deref()),
        ("hosts", "restore") => hosts_restore(),
        ("mirror", "read") => mirror_read(),
        ("mirror", "set") => mirror_set(r.content.as_deref().unwrap_or("")),
        ("mirror", "restore") => mirror_restore(),
        ("mirror", "bench") => mirror_bench(),
        _ => Err(BAD),
    }
}

fn ensure_dir(path: &str, mode: u32) -> Result<()> {
    fs::create_dir_all(path).map_err(failure)?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(failure)
}

fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let parent = path.parent().ok_or(BAD)?;
    let name = path.file_name().and_then(|s| s.to_str()).ok_or(BAD)?;
    let tmp = parent.join(format!(".{name}.ag-tmp-{}", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.set_permissions(fs::Permissions::from_mode(mode))?;
        f.sync_all()?;
        fs::rename(&tmp, path)?;
        if let Ok(dir) = fs::File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res.map_err(failure)
}

fn read_meminfo() -> (u64, u64, u64, u64) {
    let mut mem_total = 0u64;
    let mut mem_avail = 0u64;
    let mut swap_total = 0u64;
    let mut swap_free = 0u64;
    if let Ok(content) = fs::read_to_string("/proc/meminfo") {
        for line in content.lines() {
            let mut parts = line.split_whitespace();
            let Some(key) = parts.next() else { continue };
            let Some(val) = parts.next().and_then(|v| v.parse::<u64>().ok()) else {
                continue;
            };
            match key {
                "MemTotal:" => mem_total = val,
                "MemAvailable:" => mem_avail = val,
                "SwapTotal:" => swap_total = val,
                "SwapFree:" => swap_free = val,
                _ => {}
            }
        }
    }
    (mem_total, mem_avail, swap_total, swap_free)
}

fn overview() -> Result<Value> {
    let dns = dns_read().unwrap_or(Value::Null);
    let swap = swap_read().unwrap_or(Value::Null);
    let tz = tz_summary();
    let ramdisks = parse_ramdisks().unwrap_or_default();
    let mirror = mirror_read().unwrap_or(Value::Null);
    let host_count = fs::read_to_string("/etc/hosts")
        .map(|s| parse_hosts_entries(&s).len())
        .unwrap_or(0);
    Ok(json!({
        "dns": dns["active"].as_array().and_then(|a| a.first()).and_then(Value::as_str).unwrap_or(""),
        "dns_mode": dns["mode"],
        "swap_total_mb": swap["swap_total_mb"],
        "swap_used_mb": swap["swap_used_mb"],
        "timezone": tz["timezone"],
        "local_time": tz["local_time"],
        "ramdisk_count": ramdisks.len(),
        "hosts_count": host_count,
        "mirror_preset": mirror["current_preset"],
        "os_name": mirror["pretty_name"],
    }))
}

#[path = "toolbox/dns.rs"]
mod dns;
use dns::*;
#[path = "toolbox/memory.rs"]
mod memory;
use memory::*;
#[path = "toolbox/system.rs"]
mod system;
use system::*;
#[path = "toolbox/hosts.rs"]
mod hosts;
use hosts::*;
#[path = "toolbox/mirrors.rs"]
mod mirrors;
use mirrors::*;

#[cfg(test)]

mod tests {
    use super::*;

    #[test]
    fn validates_ramdisk_paths_and_hosts() {
        assert!(valid_ramdisk_path("/").is_err());
        assert!(valid_ramdisk_path("/etc/ram").is_err());
        assert!(valid_ramdisk_path("/opt/armguard-v1/ram").is_err());
        assert!(valid_ramdisk_path("/mnt/ramdisk").is_ok());
        assert!(
            validate_hosts_content("127.0.0.1 localhost\n# comment\n::1 ip6-localhost\n").is_ok()
        );
        assert!(validate_hosts_content("not-ip example.com\n").is_err());
        assert!(validate_hosts_content("127.0.0.1\n").is_err());
    }
}

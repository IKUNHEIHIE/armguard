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
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(BAD)?;
    let tmp = parent.join(format!(".{name}.ag-tmp-{}", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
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

// ---------------------------------------------------------------------------
// 1. DNS Settings
// ---------------------------------------------------------------------------

fn is_resolved_mode() -> bool {
    if !active("systemd-resolved.service") {
        return false;
    }
    fs::read_link("/etc/resolv.conf")
        .ok()
        .and_then(|p| p.to_str().map(str::to_owned))
        .is_some_and(|s| s.contains("systemd/resolve"))
}

fn parse_resolv_nameservers(content: &str) -> Vec<String> {
    content
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.starts_with('#') || trimmed.starts_with(';') {
                return None;
            }
            let mut parts = trimmed.split_whitespace();
            if parts.next()? == "nameserver" {
                let ip = parts.next()?;
                if ip.parse::<IpAddr>().is_ok() {
                    return Some(ip.to_owned());
                }
            }
            None
        })
        .collect()
}

fn active_resolved_dns() -> Vec<String> {
    let mut servers = Vec::new();
    if let Ok(content) = fs::read_to_string("/run/systemd/resolve/resolv.conf") {
        servers = parse_resolv_nameservers(&content);
    }
    if servers.is_empty() {
        if let Some(out) = text("/usr/bin/resolvectl", &["dns"]) {
            for line in out.lines() {
                if let Some((_, rest)) = line.split_once(':') {
                    for tok in rest.split_whitespace() {
                        let clean = tok.split('%').next().unwrap_or(tok);
                        if clean.parse::<IpAddr>().is_ok() && !servers.iter().any(|s| s == clean) {
                            servers.push(clean.to_owned());
                        }
                    }
                }
            }
        }
    }
    servers
}

fn parse_resolved_dropin(content: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("DNS=") {
            for tok in rest.split_whitespace() {
                if tok.parse::<IpAddr>().is_ok() {
                    out.push(tok.to_owned());
                }
            }
        }
    }
    out
}

fn dns_read() -> Result<Value> {
    let resolved = is_resolved_mode();
    if resolved {
        let custom_content = fs::read_to_string(RESOLVED_DROPIN).ok();
        let configured = custom_content
            .as_deref()
            .map(parse_resolved_dropin)
            .unwrap_or_default();
        let active_list = active_resolved_dns();
        let servers = if configured.is_empty() {
            active_list.clone()
        } else {
            configured
        };
        Ok(json!({
            "mode": "resolved",
            "servers": servers,
            "active": active_list,
            "custom": custom_content.is_some(),
        }))
    } else {
        let raw = fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
        let servers = parse_resolv_nameservers(&raw);
        let has_backup = Path::new(BACKUP_DIR).join("resolv.conf.bak").is_file();
        Ok(json!({
            "mode": "resolv_conf",
            "servers": servers,
            "active": servers,
            "custom": has_backup,
        }))
    }
}

fn validate_dns_servers(list: &[String]) -> Result<Vec<String>> {
    if list.is_empty() || list.len() > 4 {
        return Err((400, "请填写 1 至 4 个有效的 DNS 服务器 IP 地址"));
    }
    let mut clean = Vec::new();
    for raw in list {
        let s = raw.trim();
        let ip: IpAddr = s
            .parse()
            .map_err(|_| (400, "DNS 地址格式无效，请输入正确的 IPv4 或 IPv6 地址"))?;
        if ip.is_unspecified() || ip.is_multicast() {
            return Err((400, "不支持使用未指定地址或组播地址作为 DNS 服务器"));
        }
        let formatted = ip.to_string();
        if !clean.contains(&formatted) {
            clean.push(formatted);
        }
    }
    Ok(clean)
}

fn render_resolv_conf(existing: &str, servers: &[String]) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("nameserver ") || trimmed.starts_with("nameserver\t") {
            continue;
        }
        lines.push(line.to_owned());
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    for s in servers {
        lines.push(format!("nameserver {s}"));
    }
    lines.push(String::new());
    lines.join("\n")
}

fn dns_save(raw: &str) -> Result<Value> {
    #[derive(Deserialize)]
    struct Payload {
        servers: Vec<String>,
    }
    let payload: Payload = serde_json::from_str(raw).map_err(|_| BAD)?;
    let servers = validate_dns_servers(&payload.servers)?;

    if is_resolved_mode() {
        ensure_dir(RESOLVED_DROPIN_DIR, 0o755)?;
        let content = format!(
            "# Managed by ArmGuard\n[Resolve]\nDNS={}\nFallbackDNS=\n",
            servers.join(" ")
        );
        write_atomic(Path::new(RESOLVED_DROPIN), content.as_bytes(), 0o644)?;
        if !run(
            "/usr/bin/timeout",
            &["15", "/usr/bin/systemctl", "restart", "systemd-resolved.service"],
        ) {
            return Err((500, "重启 systemd-resolved 失败，请检查系统日志"));
        }
    } else {
        let existing = fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
        ensure_dir(BACKUP_DIR, 0o700)?;
        let bak = Path::new(BACKUP_DIR).join("resolv.conf.bak");
        if !bak.exists() {
            write_atomic(&bak, existing.as_bytes(), 0o600)?;
        }
        let next = render_resolv_conf(&existing, &servers);
        write_atomic(Path::new("/etc/resolv.conf"), next.as_bytes(), 0o644)?;
    }
    dns_read()
}

fn dns_restore() -> Result<Value> {
    if is_resolved_mode() {
        if Path::new(RESOLVED_DROPIN).exists() {
            fs::remove_file(RESOLVED_DROPIN).map_err(failure)?;
        }
        if !run(
            "/usr/bin/timeout",
            &["15", "/usr/bin/systemctl", "restart", "systemd-resolved.service"],
        ) {
            return Err((500, "重启 systemd-resolved 失败"));
        }
    } else {
        let bak = Path::new(BACKUP_DIR).join("resolv.conf.bak");
        if !bak.is_file() {
            return Err((404, "未找到原始 resolv.conf 备份"));
        }
        let original = fs::read(&bak).map_err(failure)?;
        write_atomic(Path::new("/etc/resolv.conf"), &original, 0o644)?;
        let _ = fs::remove_file(&bak);
    }
    dns_read()
}

fn dns_test(target: &str) -> Result<Value> {
    let domain = if target.trim().is_empty() {
        "deb.debian.org"
    } else {
        target.trim()
    };
    if domain.len() > 200
        || !domain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
    {
        return Err((400, "测试域名格式无效"));
    }
    let started = Instant::now();
    let resolved = (domain, 443).to_socket_addrs();
    let elapsed_ms = started.elapsed().as_millis() as u64;
    match resolved {
        Ok(addrs) => {
            let mut ips: Vec<String> = Vec::new();
            for addr in addrs {
                let ip = addr.ip().to_string();
                if !ips.contains(&ip) {
                    ips.push(ip);
                }
                if ips.len() >= 6 {
                    break;
                }
            }
            Ok(json!({
                "ok": !ips.is_empty(),
                "domain": domain,
                "ips": ips,
                "elapsed_ms": elapsed_ms,
            }))
        }
        Err(_) => Ok(json!({
            "ok": false,
            "domain": domain,
            "ips": [],
            "elapsed_ms": elapsed_ms,
        })),
    }
}

// ---------------------------------------------------------------------------
// 2. Swap / Virtual Memory
// ---------------------------------------------------------------------------

fn parse_proc_swaps(content: &str) -> Vec<Value> {
    let mut list = Vec::new();
    for line in content.lines().skip(1) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 5 {
            continue;
        }
        let size_kb = parts[2].parse::<u64>().unwrap_or(0);
        let used_kb = parts[3].parse::<u64>().unwrap_or(0);
        let priority = parts[4].parse::<i32>().unwrap_or(0);
        list.push(json!({
            "path": parts[0],
            "kind": parts[1],
            "size_mb": size_kb / 1024,
            "used_mb": used_kb / 1024,
            "priority": priority,
            "managed": parts[0] == SWAP_PATH,
        }));
    }
    list
}

fn disk_free_mb(path: &str) -> u64 {
    rustix::fs::statvfs(path)
        .map(|s| (s.f_bavail.saturating_mul(s.f_frsize)) / (1024 * 1024))
        .unwrap_or(0)
}

fn swap_read() -> Result<Value> {
    let (mem_total_kb, mem_avail_kb, swap_total_kb, swap_free_kb) = read_meminfo();
    let swaps_raw = fs::read_to_string("/proc/swaps").unwrap_or_default();
    let devices = parse_proc_swaps(&swaps_raw);
    let swappiness = fs::read_to_string("/proc/sys/vm/swappiness")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok());
    let managed_active_mb = devices
        .iter()
        .find(|d| d["path"] == SWAP_PATH)
        .and_then(|d| d["size_mb"].as_u64())
        .unwrap_or(0);
    let managed_file_mb = fs::metadata(SWAP_PATH)
        .map(|m| m.len() / (1024 * 1024))
        .unwrap_or(0);
    Ok(json!({
        "mem_total_mb": mem_total_kb / 1024,
        "mem_avail_mb": mem_avail_kb / 1024,
        "swap_total_mb": swap_total_kb / 1024,
        "swap_used_mb": swap_total_kb.saturating_sub(swap_free_kb) / 1024,
        "disk_free_mb": disk_free_mb("/"),
        "swappiness": swappiness,
        "managed_path": SWAP_PATH,
        "managed_size_mb": managed_active_mb.max(managed_file_mb),
        "devices": devices,
    }))
}

fn update_fstab_swap(existing: &str, enable: bool) -> String {
    let mut lines: Vec<String> = existing
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            if trimmed.contains(SWAP_MARKER) {
                return false;
            }
            let first = trimmed.split_whitespace().next().unwrap_or("");
            first != SWAP_PATH
        })
        .map(str::to_owned)
        .collect();
    if enable {
        lines.push(format!("{SWAP_PATH} none swap sw 0 0 {SWAP_MARKER}"));
    }
    lines.push(String::new());
    lines.join("\n")
}

fn allocate_swapfile(size_mb: u64) -> Result<()> {
    let size_arg = format!("{size_mb}M");
    let allocated = run(
        "/usr/bin/timeout",
        &["60", "/usr/bin/fallocate", "-l", &size_arg, SWAP_PATH],
    );
    let try_activate = |use_dd: bool| -> bool {
        if use_dd {
            let _ = fs::remove_file(SWAP_PATH);
            let count = format!("count={size_mb}");
            if !run(
                "/usr/bin/timeout",
                &[
                    "210",
                    "/usr/bin/dd",
                    "if=/dev/zero",
                    &format!("of={SWAP_PATH}"),
                    "bs=1M",
                    &count,
                    "status=none",
                ],
            ) {
                return false;
            }
        }
        if fs::set_permissions(SWAP_PATH, fs::Permissions::from_mode(0o600)).is_err() {
            return false;
        }
        if !run("/usr/bin/timeout", &["30", "/usr/sbin/mkswap", SWAP_PATH]) {
            return false;
        }
        run("/usr/bin/timeout", &["30", "/usr/sbin/swapon", SWAP_PATH])
    };

    if allocated && try_activate(false) {
        return Ok(());
    }
    if try_activate(true) {
        return Ok(());
    }
    let _ = fs::remove_file(SWAP_PATH);
    Err((
        409,
        "创建或启用 Swap 文件失败，请检查文件系统支持和剩余磁盘空间",
    ))
}

fn swap_set(raw: &str) -> Result<Value> {
    #[derive(Deserialize)]
    struct Payload {
        size_mb: u64,
    }
    let payload: Payload = serde_json::from_str(raw).map_err(|_| BAD)?;
    let size_mb = payload.size_mb;
    if size_mb != 0 && !(64..=32768).contains(&size_mb) {
        return Err((400, "Swap 大小请设置为 0（关闭）或 64 至 32768 MiB"));
    }

    let (_, mem_avail_kb, _, _) = read_meminfo();
    let swaps_raw = fs::read_to_string("/proc/swaps").unwrap_or_default();
    let managed_row = parse_proc_swaps(&swaps_raw)
        .into_iter()
        .find(|d| d["path"] == SWAP_PATH);
    let existing_file_mb = fs::metadata(SWAP_PATH)
        .map(|m| m.len() / (1024 * 1024))
        .unwrap_or(0);

    if let Some(ref row) = managed_row {
        let used_mb = row["used_mb"].as_u64().unwrap_or(0);
        let avail_mb = mem_avail_kb / 1024;
        if used_mb + 64 > avail_mb {
            return Err((
                409,
                "当前可用物理内存不足以安全卸载现有 Swap，请先释放内存后再调整",
            ));
        }
    }

    if size_mb > 0 {
        let free_after_clear = disk_free_mb("/").saturating_add(existing_file_mb);
        if free_after_clear < size_mb.saturating_add(512) {
            return Err((409, "根分区剩余磁盘空间不足（需额外保留至少 512 MiB）"));
        }
    }

    if managed_row.is_some()
        && !run("/usr/bin/timeout", &["90", "/usr/sbin/swapoff", SWAP_PATH])
    {
        return Err((409, "无法停用当前 Swap 文件，请稍后重试"));
    }
    if Path::new(SWAP_PATH).exists() {
        fs::remove_file(SWAP_PATH).map_err(failure)?;
    }

    let fstab = fs::read_to_string("/etc/fstab").unwrap_or_default();
    if size_mb == 0 {
        let next = update_fstab_swap(&fstab, false);
        write_atomic(Path::new("/etc/fstab"), next.as_bytes(), 0o644)?;
        let _ = run("/usr/bin/systemctl", &["daemon-reload"]);
        return swap_read();
    }

    allocate_swapfile(size_mb)?;
    let next = update_fstab_swap(&fstab, true);
    write_atomic(Path::new("/etc/fstab"), next.as_bytes(), 0o644)?;
    let _ = run("/usr/bin/systemctl", &["daemon-reload"]);
    swap_read()
}

// ---------------------------------------------------------------------------
// 3. Timezone Settings
// ---------------------------------------------------------------------------

fn tz_summary() -> Value {
    let timezone = text(
        "/usr/bin/timedatectl",
        &["show", "-p", "Timezone", "--value"],
    )
    .filter(|s| !s.is_empty())
    .or_else(|| {
        fs::read_to_string("/etc/timezone")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    })
    .unwrap_or_else(|| "UTC".into());
    let ntp = text("/usr/bin/timedatectl", &["show", "-p", "NTP", "--value"])
        .map(|s| s == "yes")
        .unwrap_or(false);
    let synced = text(
        "/usr/bin/timedatectl",
        &["show", "-p", "NTPSynchronized", "--value"],
    )
    .map(|s| s == "yes")
    .unwrap_or(false);
    let local_time = text("/usr/bin/date", &["+%Y-%m-%d %H:%M:%S %z"]).unwrap_or_default();
    json!({
        "timezone": timezone,
        "ntp": ntp,
        "synced": synced,
        "local_time": local_time,
    })
}

fn tz_read() -> Result<Value> {
    let mut info = tz_summary();
    let list: Vec<String> = text("/usr/bin/timedatectl", &["list-timezones"])
        .map(|s| s.lines().map(str::to_owned).collect())
        .unwrap_or_else(|| {
            vec![
                "Asia/Shanghai".into(),
                "Asia/Hong_Kong".into(),
                "Asia/Tokyo".into(),
                "Asia/Singapore".into(),
                "UTC".into(),
                "America/New_York".into(),
                "Europe/London".into(),
            ]
        });
    info["timezones"] = json!(list);
    Ok(info)
}

fn tz_set(tz: &str) -> Result<Value> {
    let tz = tz.trim();
    if tz.is_empty()
        || tz.len() > 64
        || tz.contains("..")
        || !tz
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_/+.-".contains(&b))
    {
        return Err((400, "时区名称格式无效"));
    }
    let valid_list = text("/usr/bin/timedatectl", &["list-timezones"])
        .ok_or((503, "无法读取系统时区列表"))?;
    if !valid_list.lines().any(|line| line == tz) {
        return Err((400, "系统不支持该时区，请从列表中选择"));
    }
    if !run(
        "/usr/bin/timeout",
        &["10", "/usr/bin/timedatectl", "set-timezone", tz],
    ) {
        return Err((500, "设置系统时区失败"));
    }
    tz_read()
}

fn tz_ntp(mode: &str) -> Result<Value> {
    let flag = match mode {
        "on" => "true",
        "off" => "false",
        _ => return Err(BAD),
    };
    if !run(
        "/usr/bin/timeout",
        &["10", "/usr/bin/timedatectl", "set-ntp", flag],
    ) {
        return Err((500, "切换 NTP 时间同步失败，请检查系统时间服务"));
    }
    tz_read()
}

// ---------------------------------------------------------------------------
// 4. System Password
// ---------------------------------------------------------------------------

fn login_users() -> Result<Vec<(String, u32, String, String)>> {
    let content = fs::read_to_string("/etc/passwd").map_err(failure)?;
    let mut users = Vec::new();
    for line in content.lines() {
        let parts: Vec<&str> = line.split(':').collect();
        if parts.len() < 7 {
            continue;
        }
        let name = parts[0];
        let Ok(uid) = parts[2].parse::<u32>() else {
            continue;
        };
        let home = parts[5];
        let shell = parts[6];
        if uid == 0
            || ((1000..65534).contains(&uid)
                && !shell.ends_with("/nologin")
                && !shell.ends_with("/false"))
        {
            users.push((name.to_owned(), uid, home.to_owned(), shell.to_owned()));
        }
    }
    Ok(users)
}

fn passwd_read() -> Result<Value> {
    let users: Vec<Value> = login_users()?
        .into_iter()
        .map(|(name, uid, home, shell)| json!({"name": name, "uid": uid, "home": home, "shell": shell}))
        .collect();
    Ok(json!({ "users": users }))
}

fn passwd_set(user: &str, password: &str) -> Result<Value> {
    let user = user.trim();
    if !login_users()?.iter().any(|(name, _, _, _)| name == user) {
        return Err((400, "请选择有效的系统登录账号"));
    }
    if password.len() < 8
        || password.len() > 128
        || password.contains(['\n', '\r', '\0'])
    {
        return Err((400, "系统密码长度需为 8 至 128 字节，且不能包含换行符"));
    }
    let chpasswd = if Path::new("/usr/sbin/chpasswd").is_file() {
        "/usr/sbin/chpasswd"
    } else {
        "/sbin/chpasswd"
    };
    let mut child = Command::new("/usr/bin/timeout")
        .args(["15", chpasswd])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(failure)?;
    if let Some(mut stdin) = child.stdin.take() {
        let line = format!("{user}:{password}\n");
        if stdin.write_all(line.as_bytes()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err((500, "写入密码失败"));
        }
    }
    let ok = child.wait().map_err(failure)?.success();
    if !ok {
        return Err((500, "修改系统密码失败，请检查账号状态"));
    }
    Ok(json!({ "user": user, "updated": true }))
}

// ---------------------------------------------------------------------------
// 5. RAM Disk (tmpfs)
// ---------------------------------------------------------------------------

fn valid_ramdisk_path(path: &str) -> Result<String> {
    let path = path.trim();
    if path.len() < 2
        || path.len() > 240
        || !path.starts_with('/')
        || path.ends_with('/')
        || path.contains([' ', '\t', '\n', '\r', ',', ':', '$', '"', '\''])
        || path.chars().any(char::is_control)
        || path[1..].split('/').any(|s| matches!(s, "" | "." | ".."))
    {
        return Err((400, "挂载路径无效，请填写如 /mnt/ramdisk 的绝对路径"));
    }
    let blocked_exact = [
        "/", "/bin", "/boot", "/dev", "/etc", "/home", "/lib", "/lib64", "/mnt", "/opt", "/proc",
        "/root", "/run", "/sbin", "/srv", "/sys", "/tmp", "/usr", "/var", "/www",
    ];
    if blocked_exact.contains(&path) {
        return Err((400, "不能直接挂载到系统顶层目录，请指定子目录（如 /mnt/ramdisk）"));
    }
    let blocked_prefix = [
        "/bin/",
        "/boot/",
        "/dev/",
        "/etc/",
        "/lib/",
        "/lib64/",
        "/proc/",
        "/root/",
        "/run/",
        "/sbin/",
        "/sys/",
        "/usr/",
        "/opt/armguard",
        "/var/lib/armguard",
        "/var/backups/armguard",
        "/var/log",
    ];
    if blocked_prefix.iter().any(|p| path.starts_with(p)) {
        return Err((400, "不允许在受保护的系统或面板目录下创建内存盘"));
    }
    Ok(path.to_owned())
}

fn parse_ramdisks() -> Result<Vec<Value>> {
    let fstab = fs::read_to_string("/etc/fstab").unwrap_or_default();
    let mut managed_fstab: Vec<(String, u64)> = Vec::new();
    for line in fstab.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || !trimmed.contains(RAMDISK_MARKER) {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() >= 4 && parts[2] == "tmpfs" {
            let size_mb = extract_tmpfs_size_mb(parts[3]).unwrap_or(0);
            managed_fstab.push((parts[1].to_owned(), size_mb));
        }
    }

    let mounts_raw = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let mut seen: Vec<String> = Vec::new();
    let mut list = Vec::new();

    for line in mounts_raw.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 || parts[2] != "tmpfs" {
            continue;
        }
        let mp = parts[1];
        let in_fstab = managed_fstab.iter().any(|(p, _)| p == mp);
        if !in_fstab && valid_ramdisk_path(mp).is_err() {
            continue;
        }
        let (total_mb, used_mb, avail_mb) = stat_mount_mb(mp);
        let configured_mb = extract_tmpfs_size_mb(parts[3]).unwrap_or(total_mb);
        seen.push(mp.to_owned());
        list.push(json!({
            "path": mp,
            "size_mb": configured_mb.max(total_mb),
            "used_mb": used_mb,
            "avail_mb": avail_mb,
            "mounted": true,
            "persist": in_fstab,
        }));
    }

    for (mp, size_mb) in managed_fstab {
        if !seen.contains(&mp) {
            list.push(json!({
                "path": mp,
                "size_mb": size_mb,
                "used_mb": 0,
                "avail_mb": 0,
                "mounted": false,
                "persist": true,
            }));
        }
    }
    Ok(list)
}

fn extract_tmpfs_size_mb(opts: &str) -> Option<u64> {
    for opt in opts.split(',') {
        if let Some(val) = opt.strip_prefix("size=") {
            if let Some(kb) = val.strip_suffix(['k', 'K']) {
                return kb.parse::<u64>().ok().map(|v| v / 1024);
            }
            if let Some(mb) = val.strip_suffix(['m', 'M']) {
                return mb.parse::<u64>().ok();
            }
            if let Some(gb) = val.strip_suffix(['g', 'G']) {
                return gb.parse::<u64>().ok().map(|v| v * 1024);
            }
            if let Ok(bytes) = val.parse::<u64>() {
                return Some(bytes / (1024 * 1024));
            }
        }
    }
    None
}

fn stat_mount_mb(path: &str) -> (u64, u64, u64) {
    match rustix::fs::statvfs(path) {
        Ok(s) => {
            let total = s.f_blocks.saturating_mul(s.f_frsize) / (1024 * 1024);
            let avail = s.f_bavail.saturating_mul(s.f_frsize) / (1024 * 1024);
            let free = s.f_bfree.saturating_mul(s.f_frsize) / (1024 * 1024);
            (total, total.saturating_sub(free), avail)
        }
        Err(_) => (0, 0, 0),
    }
}

fn ramdisk_read() -> Result<Value> {
    let (mem_total_kb, mem_avail_kb, _, _) = read_meminfo();
    let max_mb = (mem_total_kb / 1024) / 2;
    Ok(json!({
        "mem_total_mb": mem_total_kb / 1024,
        "mem_avail_mb": mem_avail_kb / 1024,
        "max_size_mb": max_mb.max(16),
        "list": parse_ramdisks()?,
    }))
}

fn ramdisk_add(raw: &str) -> Result<Value> {
    #[derive(Deserialize)]
    struct Payload {
        path: String,
        size_mb: u64,
        #[serde(default = "default_true")]
        persist: bool,
    }
    fn default_true() -> bool {
        true
    }
    let payload: Payload = serde_json::from_str(raw).map_err(|_| BAD)?;
    let path = valid_ramdisk_path(&payload.path)?;
    let (mem_total_kb, mem_avail_kb, _, _) = read_meminfo();
    let max_mb = ((mem_total_kb / 1024) / 2).max(16);
    if payload.size_mb < 16 || payload.size_mb > max_mb {
        return Err((400, "内存盘大小需在 16 MiB 至物理内存一半之间"));
    }
    if mem_avail_kb / 1024 < 128 {
        return Err((409, "当前系统可用内存偏低，不建议创建新的内存盘"));
    }

    let mounts_raw = fs::read_to_string("/proc/mounts").unwrap_or_default();
    if mounts_raw
        .lines()
        .any(|l| l.split_whitespace().nth(1) == Some(path.as_str()))
    {
        return Err((409, "该路径已挂载文件系统，请更换路径或先卸载"));
    }

    let p = Path::new(&path);
    if p.exists() {
        if fs::symlink_metadata(p).map_err(failure)?.is_symlink() || !p.is_dir() {
            return Err((400, "目标路径不是普通目录"));
        }
        if fs::read_dir(p).map_err(failure)?.next().is_some() {
            return Err((409, "目标目录非空，为避免隐藏已有文件，请选择空目录或新路径"));
        }
    } else {
        fs::create_dir_all(p).map_err(failure)?;
        fs::set_permissions(p, fs::Permissions::from_mode(0o755)).map_err(failure)?;
    }

    let opts = format!("size={}M,mode=0755", payload.size_mb);
    if !run(
        "/usr/bin/timeout",
        &["15", "/usr/bin/mount", "-t", "tmpfs", "-o", &opts, "tmpfs", &path],
    ) {
        return Err((500, "挂载 tmpfs 内存盘失败，请检查系统日志"));
    }

    if payload.persist {
        let fstab = fs::read_to_string("/etc/fstab").unwrap_or_default();
        let mut lines: Vec<String> = fstab
            .lines()
            .filter(|l| !(l.contains(RAMDISK_MARKER) && l.split_whitespace().nth(1) == Some(path.as_str())))
            .map(str::to_owned)
            .collect();
        lines.push(format!(
            "tmpfs {path} tmpfs defaults,{opts} 0 0 {RAMDISK_MARKER}"
        ));
        lines.push(String::new());
        write_atomic(Path::new("/etc/fstab"), lines.join("\n").as_bytes(), 0o644)?;
        let _ = run("/usr/bin/systemctl", &["daemon-reload"]);
    }
    ramdisk_read()
}

fn ramdisk_remove(target: &str) -> Result<Value> {
    let path = valid_ramdisk_path(target)?;
    let mounts_raw = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let mounted = mounts_raw.lines().any(|l| {
        let mut it = l.split_whitespace();
        it.next();
        it.next() == Some(path.as_str()) && it.next() == Some("tmpfs")
    });
    let fstab = fs::read_to_string("/etc/fstab").unwrap_or_default();
    let in_fstab = fstab.lines().any(|l| {
        l.contains(RAMDISK_MARKER) && l.split_whitespace().nth(1) == Some(path.as_str())
    });
    if !mounted && !in_fstab {
        return Err((404, "未找到对应的内存盘挂载"));
    }
    if mounted && !run("/usr/bin/timeout", &["15", "/usr/bin/umount", &path]) {
        return Err((409, "内存盘正在被进程占用，请先关闭使用该目录的程序后再卸载"));
    }
    if in_fstab {
        let mut lines: Vec<String> = fstab
            .lines()
            .filter(|l| !(l.contains(RAMDISK_MARKER) && l.split_whitespace().nth(1) == Some(path.as_str())))
            .map(str::to_owned)
            .collect();
        lines.push(String::new());
        write_atomic(Path::new("/etc/fstab"), lines.join("\n").as_bytes(), 0o644)?;
        let _ = run("/usr/bin/systemctl", &["daemon-reload"]);
    }
    ramdisk_read()
}

// ---------------------------------------------------------------------------
// 6. Hosts (/etc/hosts)
// ---------------------------------------------------------------------------

fn parse_hosts_entries(content: &str) -> Vec<Value> {
    let mut entries = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let (body, comment) = match trimmed.split_once('#') {
            Some((b, c)) => (b.trim(), c.trim()),
            None => (trimmed, ""),
        };
        let mut parts = body.split_whitespace();
        let Some(ip) = parts.next() else { continue };
        let names: Vec<&str> = parts.collect();
        if ip.parse::<IpAddr>().is_ok() && !names.is_empty() {
            entries.push(json!({
                "line": idx + 1,
                "ip": ip,
                "hosts": names.join(" "),
                "comment": comment,
            }));
        }
    }
    entries
}

fn validate_hosts_content(content: &str) -> Result<()> {
    if content.len() > MAX_HOSTS_BYTES || content.contains('\0') {
        return Err((400, "hosts 文件超过 256 KiB 或包含无效字符"));
    }
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let body = trimmed.split('#').next().unwrap_or("").trim();
        let mut parts = body.split_whitespace();
        let ip = parts.next().ok_or((400, "hosts 中存在空映射行"))?;
        if ip.parse::<IpAddr>().is_err() {
            return Err((400, "hosts 中包含无效的 IP 地址，请检查每行格式（IP 主机名）"));
        }
        let mut has_host = false;
        for name in parts {
            has_host = true;
            if name.len() > 253
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
            {
                return Err((400, "hosts 中包含无效的主机名字符"));
            }
        }
        if !has_host {
            return Err((400, "每个 IP 地址后至少需要填写一个主机名"));
        }
    }
    Ok(())
}

fn hosts_read() -> Result<Value> {
    let raw = fs::read_to_string("/etc/hosts").map_err(failure)?;
    let revision = format!("{:x}", Sha256::digest(raw.as_bytes()));
    let has_backup = Path::new(BACKUP_DIR).join("hosts.bak").is_file();
    Ok(json!({
        "raw": raw,
        "revision": revision,
        "entries": parse_hosts_entries(&raw),
        "has_backup": has_backup,
    }))
}

fn hosts_save(raw: &str, expected_rev: Option<&str>) -> Result<Value> {
    validate_hosts_content(raw)?;
    let current = fs::read_to_string("/etc/hosts").map_err(failure)?;
    let current_rev = format!("{:x}", Sha256::digest(current.as_bytes()));
    if expected_rev.is_some_and(|r| r != current_rev) {
        return Err((409, "/etc/hosts 已被其他进程修改，请刷新后再保存"));
    }
    ensure_dir(BACKUP_DIR, 0o700)?;
    let bak = Path::new(BACKUP_DIR).join("hosts.bak");
    if !bak.exists() {
        write_atomic(&bak, current.as_bytes(), 0o600)?;
    }
    let normalized = if raw.ends_with('\n') || raw.is_empty() {
        raw.to_owned()
    } else {
        format!("{raw}\n")
    };
    write_atomic(Path::new("/etc/hosts"), normalized.as_bytes(), 0o644)?;
    hosts_read()
}

fn hosts_restore() -> Result<Value> {
    let bak = Path::new(BACKUP_DIR).join("hosts.bak");
    if !bak.is_file() {
        return Err((404, "未找到原始 hosts 备份"));
    }
    let original = fs::read(&bak).map_err(failure)?;
    write_atomic(Path::new("/etc/hosts"), &original, 0o644)?;
    hosts_read()
}

// ---------------------------------------------------------------------------
// 7. APT Mirror Sources
// ---------------------------------------------------------------------------

struct OsRelease {
    id: String,
    codename: String,
    pretty: String,
    arch: String,
}

fn read_os_release() -> Result<OsRelease> {
    let raw = fs::read_to_string("/etc/os-release").map_err(failure)?;
    let mut id = String::new();
    let mut codename = String::new();
    let mut pretty = String::new();
    for line in raw.lines() {
        if let Some((k, v)) = line.split_once('=') {
            let val = v.trim().trim_matches('"').to_owned();
            match k {
                "ID" => id = val,
                "VERSION_CODENAME" => codename = val,
                "PRETTY_NAME" => pretty = val,
                _ => {}
            }
        }
    }
    if id.is_empty() || codename.is_empty() {
        return Err((500, "无法识别当前系统的发行版或代号"));
    }
    let arch = text("/usr/bin/dpkg", &["--print-architecture"]).unwrap_or_else(|| "amd64".into());
    Ok(OsRelease {
        id,
        codename,
        pretty,
        arch,
    })
}

fn mirror_urls(os_id: &str, arch: &str, preset: &str, custom: Option<&str>) -> Result<(String, String)> {
    let is_ubuntu_ports = os_id == "ubuntu" && !matches!(arch, "amd64" | "i386");
    let ubuntu_path = if is_ubuntu_ports {
        "ubuntu-ports"
    } else {
        "ubuntu"
    };
    let (main, sec) = match (os_id, preset) {
        ("debian", "official") => (
            "https://deb.debian.org/debian".into(),
            "https://security.debian.org/debian-security".into(),
        ),
        ("debian", "aliyun") => (
            "https://mirrors.aliyun.com/debian".into(),
            "https://mirrors.aliyun.com/debian-security".into(),
        ),
        ("debian", "tencent") => (
            "https://mirrors.cloud.tencent.com/debian".into(),
            "https://mirrors.cloud.tencent.com/debian-security".into(),
        ),
        ("debian", "tuna") => (
            "https://mirrors.tuna.tsinghua.edu.cn/debian".into(),
            "https://mirrors.tuna.tsinghua.edu.cn/debian-security".into(),
        ),
        ("debian", "ustc") => (
            "https://mirrors.ustc.edu.cn/debian".into(),
            "https://mirrors.ustc.edu.cn/debian-security".into(),
        ),
        ("debian", "huawei") => (
            "https://mirrors.huaweicloud.com/debian".into(),
            "https://mirrors.huaweicloud.com/debian-security".into(),
        ),
        ("ubuntu", "official") => {
            if is_ubuntu_ports {
                (
                    "http://ports.ubuntu.com/ubuntu-ports".into(),
                    "http://ports.ubuntu.com/ubuntu-ports".into(),
                )
            } else {
                (
                    "http://archive.ubuntu.com/ubuntu".into(),
                    "http://security.ubuntu.com/ubuntu".into(),
                )
            }
        }
        ("ubuntu", "aliyun") => {
            let u = format!("https://mirrors.aliyun.com/{ubuntu_path}");
            (u.clone(), u)
        }
        ("ubuntu", "tencent") => {
            let u = format!("https://mirrors.cloud.tencent.com/{ubuntu_path}");
            (u.clone(), u)
        }
        ("ubuntu", "tuna") => {
            let u = format!("https://mirrors.tuna.tsinghua.edu.cn/{ubuntu_path}");
            (u.clone(), u)
        }
        ("ubuntu", "ustc") => {
            let u = format!("https://mirrors.ustc.edu.cn/{ubuntu_path}");
            (u.clone(), u)
        }
        ("ubuntu", "huawei") => {
            let u = format!("https://mirrors.huaweicloud.com/{ubuntu_path}");
            (u.clone(), u)
        }
        ("debian" | "ubuntu", "custom") => {
            let base = custom.unwrap_or("").trim().trim_end_matches('/');
            if !(base.starts_with("https://") || base.starts_with("http://"))
                || base.len() > 200
                || base.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '\\'))
            {
                return Err((400, "请输入有效的 http:// 或 https:// 镜像源基础地址"));
            }
            if os_id == "debian" {
                let sec = if let Some(prefix) = base.strip_suffix("/debian") {
                    format!("{prefix}/debian-security")
                } else {
                    "https://security.debian.org/debian-security".into()
                };
                (base.to_owned(), sec)
            } else {
                (base.to_owned(), base.to_owned())
            }
        }
        _ => return Err((400, "当前系统或所选镜像源不受支持（支持 Debian / Ubuntu）")),
    };
    Ok((main, sec))
}

fn detect_preset(uris: &[String]) -> &'static str {
    let joined = uris.join(" ").to_ascii_lowercase();
    if joined.contains("mirrors.aliyun.com") {
        "aliyun"
    } else if joined.contains("mirrors.cloud.tencent.com") {
        "tencent"
    } else if joined.contains("mirrors.tuna.tsinghua.edu.cn") {
        "tuna"
    } else if joined.contains("mirrors.ustc.edu.cn") {
        "ustc"
    } else if joined.contains("mirrors.huaweicloud.com") {
        "huawei"
    } else if joined.contains("deb.debian.org")
        || joined.contains("archive.ubuntu.com")
        || joined.contains("ports.ubuntu.com")
    {
        "official"
    } else {
        "custom"
    }
}

fn active_apt_target(os_id: &str) -> (&'static str, PathBuf) {
    let deb822 = match os_id {
        "debian" => PathBuf::from("/etc/apt/sources.list.d/debian.sources"),
        "ubuntu" => PathBuf::from("/etc/apt/sources.list.d/ubuntu.sources"),
        _ => PathBuf::new(),
    };
    if !deb822.as_os_str().is_empty() && deb822.is_file() {
        ("deb822", deb822)
    } else {
        ("list", PathBuf::from("/etc/apt/sources.list"))
    }
}

fn extract_apt_uris(format: &str, content: &str) -> Vec<String> {
    let mut uris = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if format == "deb822" {
            if let Some(rest) = trimmed.strip_prefix("URIs:") {
                for tok in rest.split_whitespace() {
                    if let Some(path) = tok.strip_prefix("mirror+file://") {
                        if let Ok(mirror_list) = fs::read_to_string(path) {
                            for m in mirror_list.lines().map(str::trim).filter(|s| !s.is_empty() && !s.starts_with('#')) {
                                if !uris.iter().any(|u| u == m) {
                                    uris.push(m.to_owned());
                                }
                            }
                            continue;
                        }
                    }
                    if !uris.iter().any(|u| u == tok) {
                        uris.push(tok.to_owned());
                    }
                }
            }
        } else if trimmed.starts_with("deb ") || trimmed.starts_with("deb\t") {
            for tok in trimmed.split_whitespace().skip(1) {
                if tok.starts_with('[') || tok.ends_with(']') {
                    continue;
                }
                if (tok.starts_with("http://") || tok.starts_with("https://"))
                    && !uris.iter().any(|u| u == tok)
                {
                    uris.push(tok.to_owned());
                }
                break;
            }
        }
    }
    uris
}

fn render_apt_sources(os: &OsRelease, format: &str, main: &str, sec: &str) -> String {
    let c = &os.codename;
    match (os.id.as_str(), format) {
        ("debian", "deb822") => format!(
            "# Managed by ArmGuard\n\
Types: deb\n\
URIs: {main}\n\
Suites: {c} {c}-updates {c}-backports\n\
Components: main contrib non-free non-free-firmware\n\
Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg\n\n\
Types: deb\n\
URIs: {sec}\n\
Suites: {c}-security\n\
Components: main contrib non-free non-free-firmware\n\
Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg\n"
        ),
        ("debian", _) => format!(
            "# Managed by ArmGuard\n\
deb {main} {c} main contrib non-free non-free-firmware\n\
deb {main} {c}-updates main contrib non-free non-free-firmware\n\
deb {main} {c}-backports main contrib non-free non-free-firmware\n\
deb {sec} {c}-security main contrib non-free non-free-firmware\n"
        ),
        ("ubuntu", "deb822") => format!(
            "# Managed by ArmGuard\n\
Types: deb\n\
URIs: {main}\n\
Suites: {c} {c}-updates {c}-backports\n\
Components: main restricted universe multiverse\n\
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg\n\n\
Types: deb\n\
URIs: {sec}\n\
Suites: {c}-security\n\
Components: main restricted universe multiverse\n\
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg\n"
        ),
        _ => format!(
            "# Managed by ArmGuard\n\
deb {main} {c} main restricted universe multiverse\n\
deb {main} {c}-updates main restricted universe multiverse\n\
deb {main} {c}-backports main restricted universe multiverse\n\
deb {sec} {c}-security main restricted universe multiverse\n"
        ),
    }
}

fn run_apt_update() -> bool {
    run(
        "/usr/bin/systemd-run",
        &[
            "--quiet",
            "--wait",
            "--collect",
            "--unit=armguard-apt-refresh",
            "--property=RuntimeMaxSec=180",
            "/usr/bin/apt-get",
            "-o",
            "Acquire::Retries=1",
            "-o",
            "Acquire::http::Timeout=15",
            "-o",
            "Acquire::https::Timeout=15",
            "update",
        ],
    )
}

fn mirror_read() -> Result<Value> {
    let os = read_os_release()?;
    let (format, path) = active_apt_target(&os.id);
    let raw = fs::read_to_string(&path).unwrap_or_default();
    let uris = extract_apt_uris(format, &raw);
    let current_preset = detect_preset(&uris);
    let bak_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("sources.list");
    let has_backup = Path::new(BACKUP_DIR)
        .join("apt")
        .join(bak_name)
        .is_file();
    Ok(json!({
        "os_id": os.id,
        "pretty_name": os.pretty,
        "codename": os.codename,
        "arch": os.arch,
        "format": format,
        "path": path.to_string_lossy(),
        "current_uris": uris,
        "current_preset": current_preset,
        "has_backup": has_backup,
        "raw": raw,
    }))
}

fn mirror_set(raw_payload: &str) -> Result<Value> {
    #[derive(Deserialize)]
    struct Payload {
        preset: String,
        #[serde(default)]
        custom_url: String,
        #[serde(default = "default_true")]
        update_index: bool,
    }
    fn default_true() -> bool {
        true
    }
    let payload: Payload = serde_json::from_str(raw_payload).map_err(|_| BAD)?;
    let os = read_os_release()?;
    let (main, sec) = mirror_urls(
        &os.id,
        &os.arch,
        &payload.preset,
        (!payload.custom_url.trim().is_empty()).then_some(payload.custom_url.as_str()),
    )?;
    let (format, target_path) = active_apt_target(&os.id);
    let previous = fs::read(&target_path).unwrap_or_default();

    let bak_dir = Path::new(BACKUP_DIR).join("apt");
    ensure_dir(&bak_dir.to_string_lossy(), 0o700)?;
    let bak_file = bak_dir.join(
        target_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("sources.list"),
    );
    if !bak_file.exists() && !previous.is_empty() {
        write_atomic(&bak_file, &previous, 0o600)?;
    }

    let rendered = render_apt_sources(&os, format, &main, &sec);
    write_atomic(&target_path, rendered.as_bytes(), 0o644)?;

    if payload.update_index && !run_apt_update() {
        if !previous.is_empty() {
            let _ = write_atomic(&target_path, &previous, 0o644);
        }
        return Err((
            409,
            "刷新软件源索引失败（apt-get update 未通过），已自动恢复先前配置",
        ));
    }
    mirror_read()
}

fn mirror_restore() -> Result<Value> {
    let os = read_os_release()?;
    let (_, target_path) = active_apt_target(&os.id);
    let bak_file = Path::new(BACKUP_DIR).join("apt").join(
        target_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("sources.list"),
    );
    if !bak_file.is_file() {
        return Err((404, "未找到原始软件源备份"));
    }
    let original = fs::read(&bak_file).map_err(failure)?;
    write_atomic(&target_path, &original, 0o644)?;
    let _ = run_apt_update();
    mirror_read()
}

fn probe_host(host: &str, port: u16) -> Option<u64> {
    let started = Instant::now();
    let addr: SocketAddr = (host, port).to_socket_addrs().ok()?.next()?;
    TcpStream::connect_timeout(&addr, Duration::from_secs(3)).ok()?;
    Some(started.elapsed().as_millis() as u64)
}

fn mirror_bench() -> Result<Value> {
    let os = read_os_release()?;
    let official_host = if os.id == "ubuntu" {
        if matches!(os.arch.as_str(), "amd64" | "i386") {
            ("archive.ubuntu.com", 80u16)
        } else {
            ("ports.ubuntu.com", 80u16)
        }
    } else {
        ("deb.debian.org", 443u16)
    };
    let targets = [
        ("official", official_host.0, official_host.1),
        ("aliyun", "mirrors.aliyun.com", 443),
        ("tencent", "mirrors.cloud.tencent.com", 443),
        ("tuna", "mirrors.tuna.tsinghua.edu.cn", 443),
        ("ustc", "mirrors.ustc.edu.cn", 443),
        ("huawei", "mirrors.huaweicloud.com", 443),
    ];
    let mut handles = Vec::new();
    for (id, host, port) in targets {
        handles.push((id, std::thread::spawn(move || probe_host(host, port))));
    }
    let mut results = serde_json::Map::new();
    for (id, h) in handles {
        let ms = h.join().ok().flatten();
        results.insert(id.to_owned(), json!(ms));
    }
    Ok(json!({ "latency": results }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_dns_and_renders_resolv() {
        assert!(validate_dns_servers(&[]).is_err());
        assert!(validate_dns_servers(&["0.0.0.0".into()]).is_err());
        assert!(validate_dns_servers(&["not-an-ip".into()]).is_err());
        let ok = validate_dns_servers(&["1.1.1.1".into(), "8.8.8.8".into(), "1.1.1.1".into()]).unwrap();
        assert_eq!(ok, vec!["1.1.1.1", "8.8.8.8"]);
        let rendered = render_resolv_conf("search example.com\nnameserver 9.9.9.9\noptions edns0\n", &ok);
        assert!(rendered.contains("search example.com"));
        assert!(rendered.contains("options edns0"));
        assert!(rendered.contains("nameserver 1.1.1.1\nnameserver 8.8.8.8\n"));
        assert!(!rendered.contains("9.9.9.9"));
    }

    #[test]
    fn updates_fstab_swap_cleanly() {
        let orig = "UUID=abc / ext4 defaults 0 1\n/swapfile none swap sw 0 0 # armguard-swap\n";
        let off = update_fstab_swap(orig, false);
        assert!(!off.contains("/swapfile"));
        assert!(off.contains("UUID=abc"));
        let on = update_fstab_swap(&off, true);
        assert_eq!(on.matches("/swapfile").count(), 1);
    }

    #[test]
    fn validates_ramdisk_paths_and_hosts() {
        assert!(valid_ramdisk_path("/").is_err());
        assert!(valid_ramdisk_path("/etc/ram").is_err());
        assert!(valid_ramdisk_path("/opt/armguard-v1/ram").is_err());
        assert!(valid_ramdisk_path("/mnt/ramdisk").is_ok());
        assert!(validate_hosts_content("127.0.0.1 localhost\n# comment\n::1 ip6-localhost\n").is_ok());
        assert!(validate_hosts_content("not-ip example.com\n").is_err());
        assert!(validate_hosts_content("127.0.0.1\n").is_err());
    }

    #[test]
    fn renders_debian_and_ubuntu_mirrors() {
        let deb = OsRelease {
            id: "debian".into(),
            codename: "trixie".into(),
            pretty: "Debian 13".into(),
            arch: "arm64".into(),
        };
        let (m, s) = mirror_urls(&deb.id, &deb.arch, "tuna", None).unwrap();
        let text = render_apt_sources(&deb, "deb822", &m, &s);
        assert!(text.contains("https://mirrors.tuna.tsinghua.edu.cn/debian"));
        assert!(text.contains("https://mirrors.tuna.tsinghua.edu.cn/debian-security"));
        assert!(text.contains("Suites: trixie-security"));

        let ubu = OsRelease {
            id: "ubuntu".into(),
            codename: "noble".into(),
            pretty: "Ubuntu 24.04".into(),
            arch: "arm64".into(),
        };
        let (um, _) = mirror_urls(&ubu.id, &ubu.arch, "aliyun", None).unwrap();
        assert_eq!(um, "https://mirrors.aliyun.com/ubuntu-ports");
    }
}

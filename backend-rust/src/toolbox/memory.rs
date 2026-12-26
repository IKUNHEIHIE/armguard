use super::*;

fn managed_line(line: &str) -> bool {
    let mut fields = line.split_whitespace();
    fields.next() == Some(SWAP_PATH)
        && fields.nth(1) == Some("swap")
        && line.trim_end().ends_with(SWAP_MARKER)
}

fn swap_owner(fstab: &str) -> Result<bool> {
    let mut owned = false;
    for line in fstab.lines() {
        if line.split_whitespace().next() == Some(SWAP_PATH) {
            if !managed_line(line) {
                return Err((409, "/swapfile 已在系统挂载表中配置，请先核对原有设置"));
            }
            owned = true;
        }
    }
    Ok(owned)
}

fn lock_fstab() -> Result<fs::File> {
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open("/run/armguard-fstab.lock")
        .map_err(failure)?;
    rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| (409, "正在修改挂载配置，请稍后重试"))?;
    Ok(file)
}

fn parse_proc_swaps(content: &str, managed: bool) -> Vec<Value> {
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
            "managed": managed && parts[0] == SWAP_PATH,
        }));
    }
    list
}

fn disk_free_mb(path: &str) -> u64 {
    rustix::fs::statvfs(path)
        .map(|s| (s.f_bavail.saturating_mul(s.f_frsize)) / (1024 * 1024))
        .unwrap_or(0)
}

pub(super) fn swap_read() -> Result<Value> {
    let (mem_total_kb, mem_avail_kb, swap_total_kb, swap_free_kb) = read_meminfo();
    let swaps_raw = fs::read_to_string("/proc/swaps").unwrap_or_default();
    let fstab = fs::read_to_string("/etc/fstab").map_err(failure)?;
    let owned = swap_owner(&fstab).unwrap_or(false);
    let devices = parse_proc_swaps(&swaps_raw, owned);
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
        "managed_size_mb": if owned { managed_active_mb.max(managed_file_mb) } else { 0 },
        "devices": devices,
    }))
}

fn update_fstab_swap(existing: &str, enable: bool) -> String {
    let mut lines: Vec<String> = existing
        .lines()
        .filter(|line| !managed_line(line))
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

pub(super) fn swap_set(raw: &str) -> Result<Value> {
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
    let _lock = lock_fstab()?;
    let fstab = fs::read_to_string("/etc/fstab").map_err(failure)?;
    let managed = swap_owner(&fstab)?;
    let swaps_raw = fs::read_to_string("/proc/swaps").map_err(failure)?;
    let managed_row = parse_proc_swaps(&swaps_raw, managed)
        .into_iter()
        .find(|d| d["path"] == SWAP_PATH);
    if !managed && managed_row.is_some() {
        return Err((409, "当前 Swap 由系统管理，已保留原配置"));
    }
    match fs::symlink_metadata(SWAP_PATH) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(failure(e)),
        Ok(meta) if meta.is_file() && managed => {}
        Ok(_) => {
            return Err((
                409,
                "/swapfile 已存在且不属于面板管理的普通文件，已保留原文件",
            ));
        }
    }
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

    if managed_row.is_some() && !run("/usr/bin/timeout", &["90", "/usr/sbin/swapoff", SWAP_PATH]) {
        return Err((409, "无法停用当前 Swap 文件，请稍后重试"));
    }
    if Path::new(SWAP_PATH).exists() {
        fs::remove_file(SWAP_PATH).map_err(failure)?;
    }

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

pub(super) fn valid_ramdisk_path(path: &str) -> Result<String> {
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
        return Err((
            400,
            "不能直接挂载到系统顶层目录，请指定子目录（如 /mnt/ramdisk）",
        ));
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

pub(super) fn parse_ramdisks() -> Result<Vec<Value>> {
    let fstab = fs::read_to_string("/etc/fstab").map_err(failure)?;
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

pub(super) fn ramdisk_read() -> Result<Value> {
    let (mem_total_kb, mem_avail_kb, _, _) = read_meminfo();
    let max_mb = (mem_total_kb / 1024) / 2;
    Ok(json!({
        "mem_total_mb": mem_total_kb / 1024,
        "mem_avail_mb": mem_avail_kb / 1024,
        "max_size_mb": max_mb.max(16),
        "list": parse_ramdisks()?,
    }))
}

pub(super) fn ramdisk_add(raw: &str) -> Result<Value> {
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
    let _lock = lock_fstab()?;
    let fstab = fs::read_to_string("/etc/fstab").map_err(failure)?;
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
            return Err((
                409,
                "目标目录非空，为避免隐藏已有文件，请选择空目录或新路径",
            ));
        }
    } else {
        fs::create_dir_all(p).map_err(failure)?;
        fs::set_permissions(p, fs::Permissions::from_mode(0o755)).map_err(failure)?;
    }

    let opts = format!("size={}M,mode=0755", payload.size_mb);
    if !run(
        "/usr/bin/timeout",
        &[
            "15",
            "/usr/bin/mount",
            "-t",
            "tmpfs",
            "-o",
            &opts,
            "tmpfs",
            &path,
        ],
    ) {
        return Err((500, "挂载 tmpfs 内存盘失败，请检查系统日志"));
    }

    if payload.persist {
        let mut lines: Vec<String> = fstab
            .lines()
            .filter(|l| {
                !(l.contains(RAMDISK_MARKER) && l.split_whitespace().nth(1) == Some(path.as_str()))
            })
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

pub(super) fn ramdisk_remove(target: &str) -> Result<Value> {
    let path = valid_ramdisk_path(target)?;
    let _lock = lock_fstab()?;
    let mounts_raw = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let mounted = mounts_raw.lines().any(|l| {
        let mut it = l.split_whitespace();
        it.next();
        it.next() == Some(path.as_str()) && it.next() == Some("tmpfs")
    });
    let fstab = fs::read_to_string("/etc/fstab").map_err(failure)?;
    let in_fstab = fstab
        .lines()
        .any(|l| l.contains(RAMDISK_MARKER) && l.split_whitespace().nth(1) == Some(path.as_str()));
    if !mounted && !in_fstab {
        return Err((404, "未找到对应的内存盘挂载"));
    }
    if mounted && !run("/usr/bin/timeout", &["15", "/usr/bin/umount", &path]) {
        return Err((
            409,
            "内存盘正在被进程占用，请先关闭使用该目录的程序后再卸载",
        ));
    }
    if in_fstab {
        let mut lines: Vec<String> = fstab
            .lines()
            .filter(|l| {
                !(l.contains(RAMDISK_MARKER) && l.split_whitespace().nth(1) == Some(path.as_str()))
            })
            .map(str::to_owned)
            .collect();
        lines.push(String::new());
        write_atomic(Path::new("/etc/fstab"), lines.join("\n").as_bytes(), 0o644)?;
        let _ = run("/usr/bin/systemctl", &["daemon-reload"]);
    }
    ramdisk_read()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_unmanaged_swap_entries() {
        let manual = "/swapfile none swap sw 0 0\n# armguard-swap\n";
        assert!(swap_owner(manual).is_err());
        assert_eq!(update_fstab_swap(manual, false), manual);
        let proc = "Filename Type Size Used Priority\n/swapfile file 2048 0 -2\n";
        assert_eq!(parse_proc_swaps(proc, false)[0]["managed"], false);
        assert!(swap_owner(&update_fstab_swap("", true)).unwrap());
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
}

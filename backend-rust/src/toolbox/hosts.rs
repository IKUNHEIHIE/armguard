use super::*;

pub(super) fn parse_hosts_entries(content: &str) -> Vec<Value> {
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

pub(super) fn validate_hosts_content(content: &str) -> Result<()> {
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
            return Err((
                400,
                "hosts 中包含无效的 IP 地址，请检查每行格式（IP 主机名）",
            ));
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

pub(super) fn hosts_read() -> Result<Value> {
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

pub(super) fn hosts_save(raw: &str, expected_rev: Option<&str>) -> Result<Value> {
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

pub(super) fn hosts_restore() -> Result<Value> {
    let bak = Path::new(BACKUP_DIR).join("hosts.bak");
    if !bak.is_file() {
        return Err((404, "未找到原始 hosts 备份"));
    }
    let original = fs::read(&bak).map_err(failure)?;
    write_atomic(Path::new("/etc/hosts"), &original, 0o644)?;
    hosts_read()
}

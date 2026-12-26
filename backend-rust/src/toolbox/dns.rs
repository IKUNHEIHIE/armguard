use super::*;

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

pub(super) fn dns_read() -> Result<Value> {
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

pub(super) fn dns_save(raw: &str) -> Result<Value> {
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
            &[
                "15",
                "/usr/bin/systemctl",
                "restart",
                "systemd-resolved.service",
            ],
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

pub(super) fn dns_restore() -> Result<Value> {
    if is_resolved_mode() {
        if Path::new(RESOLVED_DROPIN).exists() {
            fs::remove_file(RESOLVED_DROPIN).map_err(failure)?;
        }
        if !run(
            "/usr/bin/timeout",
            &[
                "15",
                "/usr/bin/systemctl",
                "restart",
                "systemd-resolved.service",
            ],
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

pub(super) fn dns_test(target: &str) -> Result<Value> {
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_dns_and_renders_resolv() {
        assert!(validate_dns_servers(&[]).is_err());
        assert!(validate_dns_servers(&["0.0.0.0".into()]).is_err());
        assert!(validate_dns_servers(&["not-an-ip".into()]).is_err());
        let ok =
            validate_dns_servers(&["1.1.1.1".into(), "8.8.8.8".into(), "1.1.1.1".into()]).unwrap();
        assert_eq!(ok, vec!["1.1.1.1", "8.8.8.8"]);
        let rendered = render_resolv_conf(
            "search example.com\nnameserver 9.9.9.9\noptions edns0\n",
            &ok,
        );
        assert!(rendered.contains("search example.com"));
        assert!(rendered.contains("options edns0"));
        assert!(rendered.contains("nameserver 1.1.1.1\nnameserver 8.8.8.8\n"));
        assert!(!rendered.contains("9.9.9.9"));
    }
}

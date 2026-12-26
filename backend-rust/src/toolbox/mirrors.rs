use super::*;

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

fn mirror_urls(
    os_id: &str,
    arch: &str,
    preset: &str,
    custom: Option<&str>,
) -> Result<(String, String)> {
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
                || base
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '\\'))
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
                            for m in mirror_list
                                .lines()
                                .map(str::trim)
                                .filter(|s| !s.is_empty() && !s.starts_with('#'))
                            {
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

pub(super) fn mirror_read() -> Result<Value> {
    let os = read_os_release()?;
    let (format, path) = active_apt_target(&os.id);
    let raw = fs::read_to_string(&path).unwrap_or_default();
    let uris = extract_apt_uris(format, &raw);
    let current_preset = detect_preset(&uris);
    let bak_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("sources.list");
    let has_backup = Path::new(BACKUP_DIR).join("apt").join(bak_name).is_file();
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

pub(super) fn mirror_set(raw_payload: &str) -> Result<Value> {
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
    let previous = match fs::read(&target_path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(failure(e)),
    };

    let bak_dir = Path::new(BACKUP_DIR).join("apt");
    ensure_dir(&bak_dir.to_string_lossy(), 0o700)?;
    let bak_file = bak_dir.join(
        target_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("sources.list"),
    );
    if let Some(bytes) = previous.as_deref().filter(|_| !bak_file.exists()) {
        write_atomic(&bak_file, bytes, 0o600)?;
    }

    let rendered = render_apt_sources(&os, format, &main, &sec);
    write_atomic(&target_path, rendered.as_bytes(), 0o644)?;

    if payload.update_index && !run_apt_update() {
        match previous {
            Some(bytes) => write_atomic(&target_path, &bytes, 0o644)?,
            None => fs::remove_file(&target_path).map_err(failure)?,
        }
        return Err((
            409,
            "刷新软件源索引失败（apt-get update 未通过），已自动恢复先前配置",
        ));
    }
    mirror_read()
}

pub(super) fn mirror_restore() -> Result<Value> {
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

pub(super) fn mirror_bench() -> Result<Value> {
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

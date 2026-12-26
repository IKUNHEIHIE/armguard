use super::*;

fn fail2ban_installed() -> bool {
    Path::new("/usr/bin/fail2ban-client").is_file()
}

pub(super) fn fail2ban_read_jail_params() -> (u32, u32, u32, String) {
    let mut maxretry = 5u32;
    let mut findtime = 600u32;
    let mut bantime = 3600u32;
    let mut ignoreip = "127.0.0.1/8 ::1".to_owned();
    if let Ok(content) = fs::read_to_string(F2B_JAIL) {
        for line in content.lines() {
            if let Some((k, v)) = line.split_once('=') {
                match k.trim() {
                    "maxretry" => {
                        if let Ok(n) = v.trim().parse() {
                            maxretry = n;
                        }
                    }
                    "findtime" => {
                        if let Ok(n) = v.trim().parse() {
                            findtime = n;
                        }
                    }
                    "bantime" => {
                        if let Ok(n) = v.trim().parse() {
                            bantime = n;
                        }
                    }
                    "ignoreip" => ignoreip = v.trim().to_owned(),
                    _ => {}
                }
            }
        }
    }
    (maxretry, findtime, bantime, ignoreip)
}

pub(super) fn write_fail2ban_jail(
    port: u16,
    maxretry: u32,
    findtime: u32,
    bantime: u32,
    ignoreip: &str,
) -> Result<()> {
    let content = format!(
        "# Managed by ArmGuard\n[sshd]\nenabled = true\nbackend = systemd\nport = {port}\nmaxretry = {maxretry}\nfindtime = {findtime}\nbantime = {bantime}\nignoreip = {ignoreip}\n"
    );
    write_atomic(Path::new(F2B_JAIL), content.as_bytes(), 0o644)
}

fn parse_f2b_status(output: &str) -> (u64, u64, Vec<String>) {
    let mut current = 0u64;
    let mut total = 0u64;
    let mut ips = Vec::new();
    for line in output.lines() {
        if let Some((_, v)) = line.split_once("Currently banned:") {
            current = v.trim().parse().unwrap_or(0);
        } else if let Some((_, v)) = line.split_once("Total banned:") {
            total = v.trim().parse().unwrap_or(0);
        } else if let Some((_, v)) = line.split_once("Banned IP list:") {
            for ip in v.split_whitespace() {
                ips.push(ip.to_owned());
            }
        }
    }
    (current, total, ips)
}

pub(super) fn fail2ban_status() -> Value {
    let installed = fail2ban_installed();
    let running = installed && active("fail2ban.service");
    let (maxretry, findtime, bantime, ignoreip) = fail2ban_read_jail_params();
    let (currently_banned, total_banned, banned_ips) = if running {
        text("/usr/bin/fail2ban-client", &["status", "sshd"])
            .map(|s| parse_f2b_status(&s))
            .unwrap_or((0, 0, vec![]))
    } else {
        (0, 0, vec![])
    };
    json!({
        "installed": installed,
        "running": running,
        "maxretry": maxretry,
        "findtime": findtime,
        "bantime": bantime,
        "ignoreip": ignoreip,
        "currently_banned": currently_banned,
        "total_banned": total_banned,
        "banned_ips": banned_ips,
    })
}

pub(super) fn fail2ban_install() -> Result<Value> {
    if !fail2ban_installed() {
        let ok = run_privileged(
            "armguard-f2b-install",
            &[
                "/bin/bash",
                "-c",
                "DEBIAN_FRONTEND=noninteractive apt-get -o Acquire::Retries=1 update && DEBIAN_FRONTEND=noninteractive apt-get -o DPkg::Lock::Timeout=60 -y --no-install-recommends install fail2ban python3-systemd",
            ],
        );
        if !ok || !fail2ban_installed() {
            return Err((500, "安装 Fail2ban 失败，请检查软件源和网络连接"));
        }
    }
    let port = read_sshd_config().port;
    let (maxretry, findtime, bantime, ignoreip) = fail2ban_read_jail_params();
    write_fail2ban_jail(port, maxretry, findtime, bantime, &ignoreip)?;
    if !run(
        "/usr/bin/timeout",
        &[
            "20",
            "/usr/bin/systemctl",
            "enable",
            "--now",
            "fail2ban.service",
        ],
    ) {
        return Err((500, "启动 Fail2ban 服务失败，请查看系统日志"));
    }
    read_overview()
}

pub(super) fn fail2ban_toggle(mode: &str) -> Result<Value> {
    if !fail2ban_installed() {
        return if mode == "on" {
            fail2ban_install()
        } else {
            read_overview()
        };
    }
    match mode {
        "on" => {
            if !Path::new(F2B_JAIL).is_file() {
                let port = read_sshd_config().port;
                write_fail2ban_jail(port, 5, 600, 3600, "127.0.0.1/8 ::1")?;
            }
            if !run(
                "/usr/bin/timeout",
                &[
                    "20",
                    "/usr/bin/systemctl",
                    "enable",
                    "--now",
                    "fail2ban.service",
                ],
            ) {
                return Err((500, "启动 Fail2ban 失败"));
            }
        }
        "off" => {
            if !run(
                "/usr/bin/timeout",
                &[
                    "20",
                    "/usr/bin/systemctl",
                    "disable",
                    "--now",
                    "fail2ban.service",
                ],
            ) {
                return Err((500, "停止 Fail2ban 失败"));
            }
        }
        _ => return Err(BAD),
    }
    read_overview()
}

pub(super) fn fail2ban_save_config(raw: &str) -> Result<Value> {
    #[derive(Deserialize)]
    struct Payload {
        maxretry: u32,
        findtime: u32,
        bantime: u32,
        #[serde(default)]
        ignoreip: String,
    }
    let p: Payload = serde_json::from_str(raw).map_err(|_| BAD)?;
    if !(2..=50).contains(&p.maxretry)
        || !(60..=86400).contains(&p.findtime)
        || !(60..=2_592_000).contains(&p.bantime)
    {
        return Err((
            400,
            "参数超出范围：最大失败次数 2-50，检测时间 60-86400 秒，封禁时间 60-2592000 秒",
        ));
    }
    let clean_ignore = p
        .ignoreip
        .split(|c: char| c.is_whitespace() || c == ',' || c == '，')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if clean_ignore.len() > 512 || clean_ignore.chars().any(char::is_control) {
        return Err((400, "白名单 IP 格式无效"));
    }
    let ignore = if clean_ignore.is_empty() {
        "127.0.0.1/8 ::1".to_owned()
    } else {
        clean_ignore
    };
    let port = read_sshd_config().port;
    write_fail2ban_jail(port, p.maxretry, p.findtime, p.bantime, &ignore)?;
    if active("fail2ban.service") {
        let _ = run(
            "/usr/bin/timeout",
            &["20", "/usr/bin/systemctl", "restart", "fail2ban.service"],
        );
    }
    read_overview()
}

pub(super) fn fail2ban_unban(ip: &str) -> Result<Value> {
    let ip = ip.trim();
    if ip.parse::<std::net::IpAddr>().is_err() {
        return Err((400, "IP 地址无效"));
    }
    if !run(
        "/usr/bin/timeout",
        &[
            "10",
            "/usr/bin/fail2ban-client",
            "set",
            "sshd",
            "unbanip",
            ip,
        ],
    ) {
        return Err((409, "解封 IP 失败，可能已自动过期"));
    }
    fail2ban_logs()
}

pub(super) fn fail2ban_logs() -> Result<Value> {
    let status = fail2ban_status();
    let logs = fs::read_to_string("/var/log/fail2ban.log")
        .ok()
        .map(|s| {
            let lines: Vec<&str> = s.lines().collect();
            let start = lines.len().saturating_sub(120);
            lines[start..].join("\n")
        })
        .or_else(|| {
            text(
                "/usr/bin/journalctl",
                &["-u", "fail2ban", "-n", "120", "--no-pager"],
            )
        })
        .unwrap_or_default();
    Ok(json!({
        "status": status,
        "logs": logs,
    }))
}

#[test]
fn parses_status() {
    let (c, t, ips) = parse_f2b_status(
            "Status for the jail: sshd\n|- Actions\n|  |- Currently banned:\t2\n|  |- Total banned:\t5\n|  `- Banned IP list:\t1.2.3.4 5.6.7.8",
        );
    assert_eq!(
        (c, t, ips),
        (2, 5, vec!["1.2.3.4".to_owned(), "5.6.7.8".to_owned()])
    );
}

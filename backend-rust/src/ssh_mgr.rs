//! SSH management: service control, sshd config drop-in, root key/password,
//! system SSH accounts & authorized_keys, Fail2ban protection, and SSH login logs & statistics.
use super::{active, failure, run, text, Result, BAD};
use crate::protocol::Admin;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const SSH_DROPIN_DIR: &str = "/etc/ssh/sshd_config.d";
const SSH_DROPIN: &str = "/etc/ssh/sshd_config.d/00-armguard-ssh.conf";
const F2B_JAIL: &str = "/etc/fail2ban/jail.d/armguard-ssh.local";
const ROOT_KEY_PRIV: &str = "/root/.ssh/armguard_ed25519";
const ROOT_KEY_PUB: &str = "/root/.ssh/armguard_ed25519.pub";

pub(super) fn handle(r: Admin) -> Result<Value> {
    match r.name.as_str() {
        "read" => read_overview(),
        "service" => control_service(&r.target),
        "config" => save_config(r.content.as_deref().unwrap_or("")),
        "root_password" => set_user_password("root", r.content.as_deref().unwrap_or("")),
        "root_key_read" => read_root_key(),
        "root_key_gen" => generate_root_key(),
        "root_key_download" => download_root_key(),
        "accounts" => list_accounts(),
        "account_keys_read" => read_account_keys(&r.target),
        "account_keys_add" => add_account_key(&r.target, r.content.as_deref().unwrap_or("")),
        "account_keys_remove" => remove_account_key(&r.target, r.content.as_deref().unwrap_or("")),
        "account_lock" => lock_account(&r.target, r.content.as_deref().unwrap_or("")),
        "account_password" => set_user_password(&r.target, r.content.as_deref().unwrap_or("")),
        "logs" => read_logs(r.content.as_deref().unwrap_or("")),
        "f2b_install" => fail2ban_install(),
        "f2b_toggle" => fail2ban_toggle(&r.target),
        "f2b_config" => fail2ban_save_config(r.content.as_deref().unwrap_or("")),
        "f2b_unban" => fail2ban_unban(&r.target),
        "f2b_logs" => fail2ban_logs(),
        _ => Err(BAD),
    }
}

fn ssh_unit() -> &'static str {
    if run("/usr/bin/systemctl", &["cat", "ssh.service"]) {
        "ssh.service"
    } else {
        "sshd.service"
    }
}

fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(failure)?;
    }
    let name = path.file_name().and_then(|s| s.to_str()).ok_or(BAD)?;
    let tmp = path
        .parent()
        .ok_or(BAD)?
        .join(format!(".{name}.ag-tmp-{}", std::process::id()));
    let res = (|| -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.set_permissions(fs::Permissions::from_mode(mode))?;
        f.sync_all()?;
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res.map_err(failure)
}

fn run_privileged(unit: &str, args: &[&str]) -> bool {
    let mut full = vec![
        "--quiet",
        "--wait",
        "--collect",
        "--property=RuntimeMaxSec=180",
    ];
    let unit_arg = format!("--unit={unit}");
    full.push(&unit_arg);
    full.extend_from_slice(args);
    run("/usr/bin/systemd-run", &full)
}

struct SshConfig {
    port: u16,
    password_auth: bool,
    pubkey_auth: bool,
    permit_root: String, // "yes" | "prohibit-password" | "no"
}

fn read_sshd_config() -> SshConfig {
    let mut cfg = SshConfig {
        port: 22,
        password_auth: true,
        pubkey_auth: true,
        permit_root: "prohibit-password".into(),
    };
    if let Some(out) = text("/usr/sbin/sshd", &["-T"]) {
        for line in out.lines() {
            if let Some(v) = line.strip_prefix("port ") {
                if let Ok(p) = v.trim().parse::<u16>() {
                    cfg.port = p;
                }
            } else if let Some(v) = line.strip_prefix("passwordauthentication ") {
                cfg.password_auth = v.trim() == "yes";
            } else if let Some(v) = line.strip_prefix("pubkeyauthentication ") {
                cfg.pubkey_auth = v.trim() == "yes";
            } else if let Some(v) = line.strip_prefix("permitrootlogin ") {
                cfg.permit_root = match v.trim() {
                    "yes" => "yes".into(),
                    "no" => "no".into(),
                    _ => "prohibit-password".into(),
                };
            }
        }
    }
    cfg
}

fn read_overview() -> Result<Value> {
    let unit = ssh_unit();
    let running = active(unit);
    let enabled = text("/usr/bin/systemctl", &["is-enabled", unit])
        .is_some_and(|s| s == "enabled" || s == "alias" || s == "static");
    let cfg = read_sshd_config();
    let stats = compute_login_stats();
    let f2b = fail2ban_status();
    let has_root_key = Path::new(ROOT_KEY_PRIV).is_file() && Path::new(ROOT_KEY_PUB).is_file();
    Ok(json!({
        "unit": unit,
        "running": running,
        "enabled": enabled,
        "port": cfg.port,
        "password_auth": cfg.password_auth,
        "pubkey_auth": cfg.pubkey_auth,
        "permit_root": cfg.permit_root,
        "has_root_key": has_root_key,
        "stats": stats,
        "fail2ban": f2b,
    }))
}

fn control_service(action: &str) -> Result<Value> {
    let unit = ssh_unit();
    match action {
        "start" => {
            if !run(
                "/usr/bin/timeout",
                &["15", "/usr/bin/systemctl", "enable", "--now", unit],
            ) {
                return Err((500, "启动 SSH 服务失败"));
            }
        }
        "stop" => {
            if !run(
                "/usr/bin/timeout",
                &["15", "/usr/bin/systemctl", "stop", unit],
            ) {
                return Err((500, "停止 SSH 服务失败"));
            }
        }
        "restart" => {
            if !run(
                "/usr/bin/timeout",
                &["15", "/usr/bin/systemctl", "restart", unit],
            ) {
                return Err((500, "重启 SSH 服务失败"));
            }
        }
        _ => return Err(BAD),
    }
    read_overview()
}

fn save_config(raw: &str) -> Result<Value> {
    #[derive(Deserialize)]
    struct Payload {
        port: Option<u16>,
        password_auth: Option<bool>,
        pubkey_auth: Option<bool>,
        permit_root: Option<String>,
    }
    let p: Payload = serde_json::from_str(raw).map_err(|_| BAD)?;
    let cur = read_sshd_config();
    let port = p.port.unwrap_or(cur.port);
    if port == 0 || (18089..=18091).contains(&port) {
        return Err((400, "SSH 端口需为 1 至 65535，且不能占用面板端口"));
    }
    let password_auth = p.password_auth.unwrap_or(cur.password_auth);
    let pubkey_auth = p.pubkey_auth.unwrap_or(cur.pubkey_auth);
    if !password_auth && !pubkey_auth {
        return Err((400, "密码登录与密钥登录不能同时关闭，否则将无法登录 SSH"));
    }
    let permit_root = p.permit_root.unwrap_or(cur.permit_root);
    if !matches!(permit_root.as_str(), "yes" | "prohibit-password" | "no") {
        return Err((400, "Root 登录策略仅支持 yes、prohibit-password 或 no"));
    }

    fs::create_dir_all(SSH_DROPIN_DIR).map_err(failure)?;
    if port != cur.port {
        let probe = std::net::TcpListener::bind(("0.0.0.0", port))
            .map_err(|_| (409, "新 SSH 端口不可用，请更换端口"))?;
        drop(probe);
    }
    let previous = match fs::read(SSH_DROPIN) {
        Ok(v) => Some(v),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(failure(e)),
    };
    let rendered = format!(
        "# Managed by ArmGuard\nPort {port}\nPasswordAuthentication {}\nPubkeyAuthentication {}\nPermitRootLogin {permit_root}\n",
        if password_auth { "yes" } else { "no" },
        if pubkey_auth { "yes" } else { "no" },
    );
    write_atomic(Path::new(SSH_DROPIN), rendered.as_bytes(), 0o644)?;

    let restore = || -> Result<()> {
        if let Some(prev) = &previous {
            write_atomic(Path::new(SSH_DROPIN), prev, 0o644)
        } else {
            fs::remove_file(SSH_DROPIN).map_err(failure)
        }
    };
    let check = (|| {
        if !run("/usr/bin/timeout", &["10", "/usr/sbin/sshd", "-t"]) {
            return Err((409, "SSH 配置检查未通过，已回退"));
        }
        let next = read_sshd_config();
        if next.port != port
            || next.password_auth != password_auth
            || next.pubkey_auth != pubkey_auth
            || next.permit_root != permit_root
        {
            return Err((409, "其他 SSH 配置优先，修改未生效，已回退"));
        }
        if port != cur.port {
            super::firewall::ensure_ssh_port_allowed(port)?;
        }
        Ok(())
    })();
    if let Err(err) = check {
        restore()?;
        return Err(err);
    }
    let unit = ssh_unit();
    let socket = port != cur.port && active("ssh.socket");
    let restart = |expected: u16| {
        if socket
            && (!run("/usr/bin/systemctl", &["daemon-reload"])
                || !run(
                    "/usr/bin/timeout",
                    &["15", "/usr/bin/systemctl", "restart", "ssh.socket"],
                ))
        {
            return false;
        }
        let op = if port != cur.port {
            "restart"
        } else {
            "reload-or-restart"
        };
        if !run("/usr/bin/timeout", &["15", "/usr/bin/systemctl", op, unit]) {
            return false;
        }
        (0..12).any(|_| {
            if text(
                "/usr/bin/ss",
                &["-H", "-ltn", &format!("sport = :{expected}")],
            )
            .is_some_and(|v| !v.is_empty())
            {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
            false
        })
    };
    if !restart(port) {
        restore()?;
        if !restart(cur.port) {
            return Err((500, "已还原 SSH 配置，请在控制台检查监听端口和服务状态"));
        }
        return Err((409, "SSH 未在指定端口监听，已恢复原配置和服务"));
    }

    // Keep fail2ban sshd port in sync if configured
    if Path::new(F2B_JAIL).is_file() && port != cur.port {
        let f2b = fail2ban_read_jail_params();
        let _ = write_fail2ban_jail(port, f2b.0, f2b.1, f2b.2, &f2b.3);
        if active("fail2ban.service") {
            let _ = run(
                "/usr/bin/timeout",
                &["15", "/usr/bin/systemctl", "reload", "fail2ban.service"],
            );
        }
    }

    read_overview()
}

#[path = "ssh_mgr/accounts.rs"]
mod accounts;
use accounts::*;
#[path = "ssh_mgr/logs.rs"]
mod logs;
use logs::*;
#[path = "ssh_mgr/fail2ban.rs"]
mod fail2ban;
use fail2ban::*;

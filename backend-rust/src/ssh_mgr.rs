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
const ROOT_KEY_PRIV: &str = "/root/.ssh/id_ed25519";
const ROOT_KEY_PUB: &str = "/root/.ssh/id_ed25519.pub";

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
            .create(true)
            .truncate(true)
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
            if !run("/usr/bin/timeout", &["15", "/usr/bin/systemctl", "enable", "--now", unit]) {
                return Err((500, "启动 SSH 服务失败"));
            }
        }
        "stop" => {
            if !run("/usr/bin/timeout", &["15", "/usr/bin/systemctl", "stop", unit]) {
                return Err((500, "停止 SSH 服务失败"));
            }
        }
        "restart" => {
            if !run("/usr/bin/timeout", &["15", "/usr/bin/systemctl", "restart", unit]) {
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
    let previous = fs::read(SSH_DROPIN).ok();
    let rendered = format!(
        "# Managed by ArmGuard\nPort {port}\nPasswordAuthentication {}\nPubkeyAuthentication {}\nPermitRootLogin {permit_root}\n",
        if password_auth { "yes" } else { "no" },
        if pubkey_auth { "yes" } else { "no" },
    );
    write_atomic(Path::new(SSH_DROPIN), rendered.as_bytes(), 0o644)?;

    if !run("/usr/bin/timeout", &["10", "/usr/sbin/sshd", "-t"]) {
        if let Some(prev) = previous {
            let _ = write_atomic(Path::new(SSH_DROPIN), &prev, 0o644);
        } else {
            let _ = fs::remove_file(SSH_DROPIN);
        }
        return Err((409, "SSH 配置语法检查未通过（sshd -t），已自动回退"));
    }

    // Ensure firewall allows the new SSH port before restarting sshd
    if port != cur.port {
        super::firewall::ensure_ssh_port_allowed(port);
    }

    let unit = ssh_unit();
    let reloaded = if port != cur.port {
        run("/usr/bin/timeout", &["15", "/usr/bin/systemctl", "restart", unit])
    } else {
        run("/usr/bin/timeout", &["15", "/usr/bin/systemctl", "reload-or-restart", unit])
    };
    if !reloaded {
        if let Some(prev) = previous {
            let _ = write_atomic(Path::new(SSH_DROPIN), &prev, 0o644);
        } else {
            let _ = fs::remove_file(SSH_DROPIN);
        }
        let _ = run("/usr/bin/timeout", &["15", "/usr/bin/systemctl", "restart", unit]);
        return Err((500, "重载 SSH 服务失败，已恢复先前配置"));
    }

    // Keep fail2ban sshd port in sync if configured
    if Path::new(F2B_JAIL).is_file() && port != cur.port {
        let f2b = fail2ban_read_jail_params();
        let _ = write_fail2ban_jail(port, f2b.0, f2b.1, f2b.2, &f2b.3);
        if active("fail2ban.service") {
            let _ = run("/usr/bin/timeout", &["15", "/usr/bin/systemctl", "reload", "fail2ban.service"]);
        }
    }

    read_overview()
}

// ---------------------------------------------------------------------------
// Root Key & System Accounts
// ---------------------------------------------------------------------------

struct SystemUser {
    name: String,
    uid: u32,
    gid: u32,
    home: String,
    shell: String,
}

fn login_users() -> Result<Vec<SystemUser>> {
    let content = fs::read_to_string("/etc/passwd").map_err(failure)?;
    let mut users = Vec::new();
    for line in content.lines() {
        let parts: Vec<&str> = line.split(':').collect();
        if parts.len() < 7 {
            continue;
        }
        let Ok(uid) = parts[2].parse::<u32>() else { continue };
        let Ok(gid) = parts[3].parse::<u32>() else { continue };
        let shell = parts[6];
        if uid == 0
            || ((1000..65534).contains(&uid)
                && !shell.ends_with("/nologin")
                && !shell.ends_with("/false"))
        {
            users.push(SystemUser {
                name: parts[0].to_owned(),
                uid,
                gid,
                home: parts[5].to_owned(),
                shell: shell.to_owned(),
            });
        }
    }
    Ok(users)
}

fn find_user(name: &str) -> Result<SystemUser> {
    let name = name.trim();
    login_users()?
        .into_iter()
        .find(|u| u.name == name)
        .ok_or((404, "未找到该系统登录账号"))
}

fn shadow_locked(name: &str) -> bool {
    fs::read_to_string("/etc/shadow")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with(&format!("{name}:")))
                .and_then(|l| l.split(':').nth(1))
                .map(|hash| hash.starts_with('!'))
        })
        .unwrap_or(false)
}

fn authorized_keys_path(home: &str) -> PathBuf {
    PathBuf::from(home).join(".ssh").join("authorized_keys")
}

fn parse_authorized_keys(path: &Path) -> Vec<Value> {
    let Ok(content) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut keys = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() >= 2 {
            let comment = if parts.len() >= 3 {
                parts[2..].join(" ")
            } else {
                String::new()
            };
            let preview = if parts[1].len() > 28 {
                format!("{}…{}", &parts[1][..16], &parts[1][parts[1].len() - 10..])
            } else {
                parts[1].to_owned()
            };
            keys.push(json!({
                "line": idx + 1,
                "kind": parts[0],
                "preview": preview,
                "comment": comment,
                "raw": trimmed,
            }));
        }
    }
    keys
}

fn set_user_password(user: &str, password: &str) -> Result<Value> {
    let u = find_user(user)?;
    if password.len() < 8 || password.len() > 128 || password.contains(['\n', '\r', '\0']) {
        return Err((400, "密码长度需为 8 至 128 字节，且不能包含换行符"));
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
        let line = format!("{}:{password}\n", u.name);
        if stdin.write_all(line.as_bytes()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err((500, "写入密码失败"));
        }
    }
    if !child.wait().map_err(failure)?.success() {
        return Err((500, "修改密码失败"));
    }
    Ok(json!({ "user": u.name, "updated": true }))
}

fn read_root_key() -> Result<Value> {
    let pub_key = fs::read_to_string(ROOT_KEY_PUB)
        .ok()
        .map(|s| s.trim().to_owned());
    let has_private = Path::new(ROOT_KEY_PRIV).is_file();
    let authorized = parse_authorized_keys(&authorized_keys_path("/root"));
    Ok(json!({
        "has_private": has_private,
        "public_key": pub_key,
        "authorized_count": authorized.len(),
    }))
}

fn generate_root_key() -> Result<Value> {
    let ssh_dir = Path::new("/root/.ssh");
    fs::create_dir_all(ssh_dir).map_err(failure)?;
    fs::set_permissions(ssh_dir, fs::Permissions::from_mode(0o700)).map_err(failure)?;
    let _ = fs::remove_file(ROOT_KEY_PRIV);
    let _ = fs::remove_file(ROOT_KEY_PUB);
    if !run(
        "/usr/bin/timeout",
        &[
            "15",
            "/usr/bin/ssh-keygen",
            "-t",
            "ed25519",
            "-N",
            "",
            "-C",
            "armguard-root",
            "-f",
            ROOT_KEY_PRIV,
        ],
    ) {
        return Err((500, "生成 Root SSH 密钥对失败"));
    }
    let _ = fs::set_permissions(ROOT_KEY_PRIV, fs::Permissions::from_mode(0o600));
    let _ = fs::set_permissions(ROOT_KEY_PUB, fs::Permissions::from_mode(0o644));
    let pub_key = fs::read_to_string(ROOT_KEY_PUB)
        .map_err(failure)?
        .trim()
        .to_owned();
    let priv_key = fs::read_to_string(ROOT_KEY_PRIV).map_err(failure)?;

    // Append public key into /root/.ssh/authorized_keys
    let auth_path = authorized_keys_path("/root");
    let mut existing = fs::read_to_string(&auth_path).unwrap_or_default();
    if !existing.lines().any(|l| l.trim() == pub_key) {
        if !existing.is_empty() && !existing.ends_with('\n') {
            existing.push('\n');
        }
        existing.push_str(&pub_key);
        existing.push('\n');
        write_atomic(&auth_path, existing.as_bytes(), 0o600)?;
    }
    Ok(json!({
        "has_private": true,
        "public_key": pub_key,
        "private_key": priv_key,
    }))
}

fn download_root_key() -> Result<Value> {
    if !Path::new(ROOT_KEY_PRIV).is_file() {
        return Err((404, "尚未生成 Root 托管密钥，请先点击「生成密钥」"));
    }
    let priv_key = fs::read_to_string(ROOT_KEY_PRIV).map_err(failure)?;
    Ok(json!({
        "filename": "armguard_root_ed25519",
        "private_key": priv_key,
    }))
}

fn list_accounts() -> Result<Value> {
    let list: Vec<Value> = login_users()?
        .into_iter()
        .map(|u| {
            let keys_count = parse_authorized_keys(&authorized_keys_path(&u.home)).len();
            let locked = shadow_locked(&u.name);
            json!({
                "name": u.name,
                "uid": u.uid,
                "home": u.home,
                "shell": u.shell,
                "locked": locked,
                "keys_count": keys_count,
            })
        })
        .collect();
    Ok(json!({ "list": list }))
}

fn read_account_keys(user: &str) -> Result<Value> {
    let u = find_user(user)?;
    let keys = parse_authorized_keys(&authorized_keys_path(&u.home));
    Ok(json!({ "user": u.name, "keys": keys }))
}

fn validate_pubkey(raw: &str) -> Result<String> {
    let line = raw.trim();
    if line.is_empty() || line.len() > 8192 || line.contains(['\n', '\r', '\0']) {
        return Err((400, "请输入单行有效的 SSH 公钥"));
    }
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 2
        || !matches!(
            parts[0],
            "ssh-ed25519"
                | "ssh-rsa"
                | "ecdsa-sha2-nistp256"
                | "ecdsa-sha2-nistp384"
                | "ecdsa-sha2-nistp521"
                | "sk-ssh-ed25519@openssh.com"
                | "sk-ecdsa-sha2-nistp256@openssh.com"
        )
    {
        return Err((400, "公钥格式无效，需以 ssh-ed25519、ssh-rsa 或 ecdsa-sha2 开头"));
    }
    Ok(line.to_owned())
}

fn chown_user(path: &Path, uid: u32, gid: u32) {
    let owner = format!("{uid}:{gid}");
    let _ = run("/usr/bin/chown", &[&owner, &path.to_string_lossy()]);
}

fn add_account_key(user: &str, raw_key: &str) -> Result<Value> {
    let u = find_user(user)?;
    let key = validate_pubkey(raw_key)?;
    let ssh_dir = PathBuf::from(&u.home).join(".ssh");
    fs::create_dir_all(&ssh_dir).map_err(failure)?;
    fs::set_permissions(&ssh_dir, fs::Permissions::from_mode(0o700)).map_err(failure)?;
    chown_user(&ssh_dir, u.uid, u.gid);

    let auth_path = authorized_keys_path(&u.home);
    let mut content = fs::read_to_string(&auth_path).unwrap_or_default();
    if content.lines().any(|l| l.trim() == key) {
        return Err((409, "该公钥已存在于此账号中"));
    }
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content.push_str(&key);
    content.push('\n');
    write_atomic(&auth_path, content.as_bytes(), 0o600)?;
    chown_user(&auth_path, u.uid, u.gid);
    read_account_keys(&u.name)
}

fn remove_account_key(user: &str, raw_key: &str) -> Result<Value> {
    let u = find_user(user)?;
    let needle = raw_key.trim();
    let auth_path = authorized_keys_path(&u.home);
    let content = fs::read_to_string(&auth_path).map_err(|_| (404, "未找到 authorized_keys 文件"))?;
    let mut lines: Vec<&str> = content.lines().filter(|l| l.trim() != needle).collect();
    lines.push("");
    write_atomic(&auth_path, lines.join("\n").as_bytes(), 0o600)?;
    chown_user(&auth_path, u.uid, u.gid);
    read_account_keys(&u.name)
}

fn lock_account(user: &str, mode: &str) -> Result<Value> {
    let u = find_user(user)?;
    if u.uid == 0 {
        return Err((400, "不允许直接锁定 root 账号，请使用上方的 Root 登录策略"));
    }
    let flag = match mode.trim() {
        "lock" => "-L",
        "unlock" => "-U",
        _ => return Err(BAD),
    };
    let usermod = if Path::new("/usr/sbin/usermod").is_file() {
        "/usr/sbin/usermod"
    } else {
        "/sbin/usermod"
    };
    if !run("/usr/bin/timeout", &["10", usermod, flag, &u.name]) {
        return Err((500, "变更系统账号状态失败"));
    }
    list_accounts()
}

// ---------------------------------------------------------------------------
// SSH Login Logs & Statistics
// ---------------------------------------------------------------------------

struct LogEvent {
    time: String,
    day_prefix: String,
    status: &'static str, // "success" | "failed"
    user: String,
    ip: String,
    port: String,
    method: String,
}

fn parse_ssh_log_line(line: &str) -> Option<LogEvent> {
    // Example journalctl --output=short-iso:
    // 2026-12-24T15:02:54+08:00 host sshd-session[123]: Accepted publickey for admin from 35.212.200.142 port 52638 ssh2
    // 2026-12-24T07:36:41+00:00 host sshd-session[123]: Failed password for invalid user admin from 2.57.121.25 port 11080 ssh2
    let mut parts = line.splitn(2, ' ');
    let ts_raw = parts.next()?;
    let rest = parts.next()?;
    let (_, msg) = rest.split_once(": ")?;

    let (status, after_prefix) = if let Some(s) = msg.strip_prefix("Accepted ") {
        ("success", s)
    } else if let Some(s) = msg.strip_prefix("Failed ") {
        ("failed", s)
    } else {
        return None;
    };

    let (method, after_for) = after_prefix.split_once(" for ")?;
    let after_for = after_for.strip_prefix("invalid user ").unwrap_or(after_for);
    let (user, after_from) = after_for.split_once(" from ")?;
    let mut tail = after_from.split_whitespace();
    let ip = tail.next()?.to_owned();
    let port = match (tail.next(), tail.next()) {
        (Some("port"), Some(p)) => p.to_owned(),
        _ => String::new(),
    };

    let day_prefix = ts_raw.get(..10).unwrap_or("").to_owned();
    let time = ts_raw
        .get(..19)
        .map(|s| s.replace('T', " "))
        .unwrap_or_else(|| ts_raw.to_owned());

    Some(LogEvent {
        time,
        day_prefix,
        status,
        user: user.to_owned(),
        ip,
        port,
        method: method.to_owned(),
    })
}

fn fetch_ssh_events(days: u32) -> Vec<LogEvent> {
    let since = format!("{days} days ago");
    let raw = text(
        "/usr/bin/journalctl",
        &[
            "-u",
            "ssh",
            "-u",
            "sshd",
            "--since",
            &since,
            "--output=short-iso",
            "--no-pager",
            "-n",
            "3000",
        ],
    )
    .unwrap_or_default();
    raw.lines().filter_map(parse_ssh_log_line).collect()
}

fn date_prefix(days_ago: u32) -> String {
    let arg = if days_ago == 0 {
        "today".to_owned()
    } else {
        format!("{days_ago} days ago")
    };
    text("/usr/bin/date", &["-d", &arg, "+%Y-%m-%d"]).unwrap_or_default()
}

fn compute_login_stats() -> Value {
    let events = fetch_ssh_events(7);
    let today_str = date_prefix(0);
    let yest_str = date_prefix(1);
    let (mut t_ok, mut t_fail) = (0u64, 0u64);
    let (mut y_ok, mut y_fail) = (0u64, 0u64);
    let (mut w_ok, mut w_fail) = (0u64, 0u64);
    for e in &events {
        let ok = e.status == "success";
        if ok {
            w_ok += 1;
        } else {
            w_fail += 1;
        }
        if e.day_prefix == today_str {
            if ok {
                t_ok += 1;
            } else {
                t_fail += 1;
            }
        } else if e.day_prefix == yest_str {
            if ok {
                y_ok += 1;
            } else {
                y_fail += 1;
            }
        }
    }
    json!({
        "today": {"success": t_ok, "failed": t_fail},
        "yesterday": {"success": y_ok, "failed": y_fail},
        "week": {"success": w_ok, "failed": w_fail},
    })
}

fn read_logs(raw: &str) -> Result<Value> {
    #[derive(Default, Deserialize)]
    struct Query {
        #[serde(default)]
        status: String, // "all" | "success" | "failed"
        #[serde(default)]
        query: String,
        #[serde(default)]
        days: u32,
    }
    let q: Query = if raw.is_empty() {
        Query::default()
    } else {
        serde_json::from_str(raw).map_err(|_| BAD)?
    };
    let days = match q.days {
        1 => 1,
        30 => 30,
        _ => 7,
    };
    let needle = q.query.trim().to_ascii_lowercase();
    let mut list: Vec<Value> = fetch_ssh_events(days)
        .into_iter()
        .rev()
        .filter(|e| {
            (q.status.is_empty() || q.status == "all" || e.status == q.status)
                && (needle.is_empty()
                    || e.ip.to_ascii_lowercase().contains(&needle)
                    || e.user.to_ascii_lowercase().contains(&needle)
                    || e.method.to_ascii_lowercase().contains(&needle))
        })
        .take(300)
        .map(|e| {
            json!({
                "time": e.time,
                "status": e.status,
                "user": e.user,
                "ip": e.ip,
                "port": e.port,
                "method": e.method,
            })
        })
        .collect();
    list.truncate(300);
    Ok(json!({ "list": list }))
}

// ---------------------------------------------------------------------------
// Fail2ban (SSH Protection)
// ---------------------------------------------------------------------------

fn fail2ban_installed() -> bool {
    Path::new("/usr/bin/fail2ban-client").is_file()
}

fn fail2ban_read_jail_params() -> (u32, u32, u32, String) {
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

fn write_fail2ban_jail(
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

fn fail2ban_status() -> Value {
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

fn fail2ban_install() -> Result<Value> {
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
    if !run("/usr/bin/timeout", &["20", "/usr/bin/systemctl", "enable", "--now", "fail2ban.service"]) {
        return Err((500, "启动 Fail2ban 服务失败，请查看系统日志"));
    }
    read_overview()
}

fn fail2ban_toggle(mode: &str) -> Result<Value> {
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
            if !run("/usr/bin/timeout", &["20", "/usr/bin/systemctl", "enable", "--now", "fail2ban.service"]) {
                return Err((500, "启动 Fail2ban 失败"));
            }
        }
        "off" => {
            if !run("/usr/bin/timeout", &["20", "/usr/bin/systemctl", "disable", "--now", "fail2ban.service"]) {
                return Err((500, "停止 Fail2ban 失败"));
            }
        }
        _ => return Err(BAD),
    }
    read_overview()
}

fn fail2ban_save_config(raw: &str) -> Result<Value> {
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
        return Err((400, "参数超出范围：最大失败次数 2-50，检测时间 60-86400 秒，封禁时间 60-2592000 秒"));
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
        let _ = run("/usr/bin/timeout", &["20", "/usr/bin/systemctl", "restart", "fail2ban.service"]);
    }
    read_overview()
}

fn fail2ban_unban(ip: &str) -> Result<Value> {
    let ip = ip.trim();
    if ip.parse::<std::net::IpAddr>().is_err() {
        return Err((400, "IP 地址无效"));
    }
    if !run(
        "/usr/bin/timeout",
        &["10", "/usr/bin/fail2ban-client", "set", "sshd", "unbanip", ip],
    ) {
        return Err((409, "解封 IP 失败，可能已自动过期"));
    }
    fail2ban_logs()
}

fn fail2ban_logs() -> Result<Value> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ssh_log_lines() {
        let ok = parse_ssh_log_line(
            "2026-12-24T15:02:54+08:00 host sshd-session[572331]: Accepted publickey for admin from 35.212.200.142 port 52638 ssh2: RSA SHA256:abc",
        )
        .unwrap();
        assert_eq!(ok.status, "success");
        assert_eq!(ok.user, "admin");
        assert_eq!(ok.ip, "35.212.200.142");
        assert_eq!(ok.method, "publickey");
        assert_eq!(ok.day_prefix, "2026-12-24");

        let fail = parse_ssh_log_line(
            "2026-12-24T07:36:41+00:00 host sshd-session[1046036]: Failed password for invalid user admin from 2.57.121.25 port 11080 ssh2",
        )
        .unwrap();
        assert_eq!(fail.status, "failed");
        assert_eq!(fail.user, "admin");
        assert_eq!(fail.ip, "2.57.121.25");
        assert_eq!(fail.port, "11080");
    }

    #[test]
    fn validates_pubkeys_and_f2b() {
        assert!(validate_pubkey("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITest user@host").is_ok());
        assert!(validate_pubkey("invalid-key abc").is_err());
        let (c, t, ips) = parse_f2b_status(
            "Status for the jail: sshd\n|- Actions\n|  |- Currently banned:\t2\n|  |- Total banned:\t5\n|  `- Banned IP list:\t1.2.3.4 5.6.7.8",
        );
        assert_eq!((c, t, ips), (2, 5, vec!["1.2.3.4".to_owned(), "5.6.7.8".to_owned()]));
    }
}

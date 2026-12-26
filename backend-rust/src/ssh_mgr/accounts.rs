use super::*;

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
        let Ok(uid) = parts[2].parse::<u32>() else {
            continue;
        };
        let Ok(gid) = parts[3].parse::<u32>() else {
            continue;
        };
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

pub(super) fn set_user_password(user: &str, password: &str) -> Result<Value> {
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

pub(super) fn read_root_key() -> Result<Value> {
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

pub(super) fn generate_root_key() -> Result<Value> {
    let ssh_dir = Path::new("/root/.ssh");
    fs::create_dir_all(ssh_dir).map_err(failure)?;
    fs::set_permissions(ssh_dir, fs::Permissions::from_mode(0o700)).map_err(failure)?;
    if Path::new(ROOT_KEY_PRIV).exists() || Path::new(ROOT_KEY_PUB).exists() {
        return Err((
            409,
            "已有托管密钥，已保留原文件。请下载已有密钥或在系统账号中添加公钥",
        ));
    }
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
    let mut existing = key_file(&auth_path)?;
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

pub(super) fn download_root_key() -> Result<Value> {
    if !Path::new(ROOT_KEY_PRIV).is_file() {
        return Err((404, "尚未生成 Root 托管密钥，请先点击「生成密钥」"));
    }
    let priv_key = fs::read_to_string(ROOT_KEY_PRIV).map_err(failure)?;
    Ok(json!({
        "filename": "armguard_root_ed25519",
        "private_key": priv_key,
    }))
}

pub(super) fn list_accounts() -> Result<Value> {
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

pub(super) fn read_account_keys(user: &str) -> Result<Value> {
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
        return Err((
            400,
            "公钥格式无效，需以 ssh-ed25519、ssh-rsa 或 ecdsa-sha2 开头",
        ));
    }
    Ok(line.to_owned())
}

fn key_file(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(failure(e)),
    }
}

fn chown_user(path: &Path, uid: u32, gid: u32) {
    let owner = format!("{uid}:{gid}");
    let _ = run("/usr/bin/chown", &[&owner, &path.to_string_lossy()]);
}

pub(super) fn add_account_key(user: &str, raw_key: &str) -> Result<Value> {
    let u = find_user(user)?;
    let key = validate_pubkey(raw_key)?;
    let ssh_dir = PathBuf::from(&u.home).join(".ssh");
    fs::create_dir_all(&ssh_dir).map_err(failure)?;
    fs::set_permissions(&ssh_dir, fs::Permissions::from_mode(0o700)).map_err(failure)?;
    chown_user(&ssh_dir, u.uid, u.gid);

    let auth_path = authorized_keys_path(&u.home);
    let mut content = key_file(&auth_path)?;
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

pub(super) fn remove_account_key(user: &str, raw_key: &str) -> Result<Value> {
    let u = find_user(user)?;
    let needle = raw_key.trim();
    let auth_path = authorized_keys_path(&u.home);
    let content =
        fs::read_to_string(&auth_path).map_err(|_| (404, "未找到 authorized_keys 文件"))?;
    let mut lines: Vec<&str> = content.lines().filter(|l| l.trim() != needle).collect();
    lines.push("");
    write_atomic(&auth_path, lines.join("\n").as_bytes(), 0o600)?;
    chown_user(&auth_path, u.uid, u.gid);
    read_account_keys(&u.name)
}

pub(super) fn lock_account(user: &str, mode: &str) -> Result<Value> {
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

#[test]
fn parses_public_keys() {
    assert!(validate_pubkey("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITest user@host").is_ok());
    assert!(validate_pubkey("invalid-key abc").is_err());
}

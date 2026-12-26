use super::*;

pub(super) fn tz_summary() -> Value {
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

pub(super) fn tz_read() -> Result<Value> {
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

pub(super) fn tz_set(tz: &str) -> Result<Value> {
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
    let valid_list =
        text("/usr/bin/timedatectl", &["list-timezones"]).ok_or((503, "无法读取系统时区列表"))?;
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

pub(super) fn tz_ntp(mode: &str) -> Result<Value> {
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

pub(super) fn passwd_read() -> Result<Value> {
    let users: Vec<Value> = login_users()?
        .into_iter()
        .map(|(name, uid, home, shell)| json!({"name": name, "uid": uid, "home": home, "shell": shell}))
        .collect();
    Ok(json!({ "users": users }))
}

pub(super) fn passwd_set(user: &str, password: &str) -> Result<Value> {
    let user = user.trim();
    if !login_users()?.iter().any(|(name, _, _, _)| name == user) {
        return Err((400, "请选择有效的系统登录账号"));
    }
    if password.len() < 8 || password.len() > 128 || password.contains(['\n', '\r', '\0']) {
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

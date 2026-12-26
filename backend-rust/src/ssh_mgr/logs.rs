use super::*;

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
    // 2026-12-24T15:02:54+08:00 host sshd-session[123]: Accepted publickey for admin from 192.0.2.42 port 52638 ssh2
    // 2026-12-24T07:36:41+00:00 host sshd-session[123]: Failed password for invalid user admin from 203.0.113.25 port 11080 ssh2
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

pub(super) fn compute_login_stats() -> Value {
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

pub(super) fn read_logs(raw: &str) -> Result<Value> {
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

#[cfg(test)]

mod tests {
    use super::*;

    #[test]
    fn parses_ssh_log_lines() {
        let ok = parse_ssh_log_line(
            "2026-12-24T15:02:54+08:00 host sshd-session[572331]: Accepted publickey for admin from 192.0.2.42 port 52638 ssh2: RSA SHA256:abc",
        )
        .unwrap();
        assert_eq!(ok.status, "success");
        assert_eq!(ok.user, "admin");
        assert_eq!(ok.ip, "192.0.2.42");
        assert_eq!(ok.method, "publickey");
        assert_eq!(ok.day_prefix, "2026-12-24");

        let fail = parse_ssh_log_line(
            "2026-12-24T07:36:41+00:00 host sshd-session[1046036]: Failed password for invalid user admin from 203.0.113.25 port 11080 ssh2",
        )
        .unwrap();
        assert_eq!(fail.status, "failed");
        assert_eq!(fail.user, "admin");
        assert_eq!(fail.ip, "203.0.113.25");
        assert_eq!(fail.port, "11080");
    }

    #[test]
    fn validates_pubkeys_and_f2b() {}
}

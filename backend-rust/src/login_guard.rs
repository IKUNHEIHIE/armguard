//! Panel login protection. Never change network firewall rules for a failed login.
use crate::{
    db::audit,
    error::{Error, Result},
};
use axum::{
    extract::connect_info::Connected,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    serve::IncomingStream,
    Json,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::IpAddr;

mod puzzle;

#[derive(Clone)]
pub struct Peer {
    address: IpAddr,
    local_http: bool,
}

impl Connected<IncomingStream<'_, tokio::net::TcpListener>> for Peer {
    fn connect_info(s: IncomingStream<'_, tokio::net::TcpListener>) -> Self {
        Self {
            address: s.remote_addr().ip().to_canonical(),
            local_http: true,
        }
    }
}
impl Connected<IncomingStream<'_, crate::tls::TlsListener>> for Peer {
    fn connect_info(s: IncomingStream<'_, crate::tls::TlsListener>) -> Self {
        Self {
            address: s.remote_addr().ip().to_canonical(),
            local_http: false,
        }
    }
}
impl Peer {
    pub fn source(&self, headers: &HeaderMap) -> String {
        // The bundled Nginx overwrites XFF with $remote_addr. Never trust
        // forwarded headers on the public TLS listener, even from loopback.
        if self.local_http && self.address.is_loopback() {
            let mut values = headers.get_all("x-forwarded-for").iter();
            if let Some(ip) = values
                .next()
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.rsplit(',').next()?.trim().parse::<IpAddr>().ok())
                .filter(|_| values.next().is_none())
            {
                return ip.to_canonical().to_string();
            }
        }
        self.address.to_string()
    }
}

#[derive(Deserialize)]
pub struct Answer {
    id: String,
    x: u16,
}

pub enum Denial {
    Credentials,
    Puzzle(&'static str, Value),
    Blocked(i64),
}
impl IntoResponse for Denial {
    fn into_response(self) -> Response {
        let (status, msg, data) = match self {
            Self::Credentials => (
                StatusCode::UNAUTHORIZED,
                "账号、密码或动态码错误",
                Value::Null,
            ),
            Self::Puzzle(reason, puzzle) => {
                (StatusCode::UNAUTHORIZED, reason, json!({"puzzle":puzzle}))
            }
            Self::Blocked(seconds) => (
                StatusCode::TOO_MANY_REQUESTS,
                "此 IP 已暂停登录",
                json!({"retry_after":seconds}),
            ),
        };
        let mut response = (
            status,
            Json(json!({"code":status.as_u16(),"message":msg,"data":data})),
        )
            .into_response();
        if let Some(seconds) = data["retry_after"].as_u64() {
            response.headers_mut().insert("retry-after", seconds.into());
        }
        response
    }
}

const CHALLENGE_AFTER: i64 = 3;
const BAN_AFTER: i64 = 5;

// The single panel DB connection also owns an ephemeral, bounded puzzle store.
// Never persist puzzle answers to the panel backup or send coordinates to JS.
fn challenge(c: &Connection, ip: &str, name: &str, msg: &'static str) -> Result<Denial> {
    let (target, image) = puzzle::generate()?;
    let id = crate::auth::secret();
    c.execute("INSERT OR REPLACE INTO login_puzzles(ip,name,id,x,expires) VALUES(?,?,?,?,unixepoch()+120)",
        params![ip,name,id,target])?;
    c.execute("DELETE FROM login_puzzles WHERE expires<=unixepoch() OR rowid <= (SELECT max(rowid)-1024 FROM login_puzzles)",[])?;
    Ok(Denial::Puzzle(
        msg,
        json!({"id":id,"board":image.0,"piece":image.1}),
    ))
}

pub fn check(
    c: &Connection,
    ip: &str,
    name: &str,
    answer: Option<Answer>,
    refresh: bool,
) -> Result<Option<Denial>> {
    let (count,remaining)=c.query_row("SELECT failures,blocked_until-unixepoch() FROM login_sources WHERE ip=? AND last_failure>unixepoch()-86400",
        [ip],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).optional()?.unwrap_or_default();
    if remaining > 0 {
        return Ok(Some(Denial::Blocked(remaining)));
    }
    let required=count>=CHALLENGE_AFTER || c.query_row(
        "SELECT EXISTS(SELECT 1 FROM users WHERE username=? AND enabled=1 AND locked_until>unixepoch())",
        [name],|r|r.get::<_,bool>(0))?;
    if !required {
        return Ok(None);
    }
    let current = c
        .query_row(
            "SELECT id,x,expires-unixepoch(),name FROM login_puzzles WHERE ip=?",
            [ip],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u16>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?;
    if let Some((id, x, remaining, owner)) = current.filter(|(_, _, left, _)| *left > 0) {
        if !refresh && owner == name {
            if let Some(proof) = answer {
                if proof.id == id {
                    c.execute("DELETE FROM login_puzzles WHERE ip=?", [ip])?;
                    if x.abs_diff(proof.x) <= 4 {
                        return Ok(None);
                    }
                    return failed(c, ip, name, Some("拼图未对齐，请重试")).map(Some);
                }
            } else {
                return failed(c, ip, name, Some("请完成滑块拼图后再登录")).map(Some);
            }
        }
        // Bound repeated image refreshes and stale submissions without
        // counting an expired or previously used challenge as a failure.
        if remaining >= 120 {
            return Err(Error(StatusCode::TOO_MANY_REQUESTS, "请稍候一秒再试"));
        }
    }
    Ok(Some(challenge(
        c,
        ip,
        name,
        if refresh {
            "请完成滑块拼图"
        } else {
            "请拖动滑块完成新拼图"
        },
    )?))
}

pub fn failed(
    c: &Connection,
    ip: &str,
    name: &str,
    puzzle_error: Option<&'static str>,
) -> Result<Denial> {
    // Reject an overloaded table instead of evicting an active ban.
    c.execute(
        "DELETE FROM login_sources WHERE last_failure<=unixepoch()-86400",
        [],
    )?;
    let (count, strikes) = c
        .query_row(
            "SELECT failures+1,strikes FROM login_sources WHERE ip=?",
            [ip],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?
        .unwrap_or((1, 0));
    if count == 1 && strikes == 0 {
        c.execute("DELETE FROM login_sources WHERE ip IN
            (SELECT ip FROM login_sources WHERE blocked_until<=unixepoch() AND ip<>? ORDER BY last_failure LIMIT 1)
            AND (SELECT count(*) FROM login_sources)>=4096",[ip])?;
        if c.query_row("SELECT count(*)>=4096 FROM login_sources", [], |r| {
            r.get::<_, bool>(0)
        })? {
            return Err(Error(
                StatusCode::TOO_MANY_REQUESTS,
                "登录请求过多，请稍后重试",
            ));
        }
    }
    let ban = count >= BAN_AFTER
        && !c.query_row(
            "SELECT EXISTS(SELECT 1 FROM login_trusted WHERE ip=?)",
            [ip],
            |r| r.get::<_, bool>(0),
        )?;
    let duration = if ban { 900 << strikes.min(2) } else { 0i64 };
    c.execute(
        "INSERT OR REPLACE INTO login_sources(ip,failures,last_failure,strikes,blocked_until)
        VALUES(?,?,unixepoch(),?,unixepoch()+?)",
        params![
            ip,
            if ban { 0 } else { count.min(BAN_AFTER) },
            (strikes + ban as i64).min(2),
            duration
        ],
    )?;
    if ban {
        audit(c, "system", "login_ban", ip, "blocked")?;
        c.execute("INSERT INTO notices(at,metric,value,threshold,active,source_ip) VALUES(unixepoch(),'login_ban',?,?,1,?)",
            params![duration/60,BAN_AFTER,ip])?;
        return Ok(Denial::Blocked(duration));
    }
    if let Some(reason) = puzzle_error {
        return challenge(c, ip, name, reason);
    }
    if count>=CHALLENGE_AFTER || c.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE username=? AND enabled=1 AND locked_until>unixepoch())",[name],|r|r.get::<_,bool>(0))? {
        return challenge(c,ip,name,"账号、密码或动态码错误，请完成拼图后重试");
    }
    Ok(Denial::Credentials)
}

pub fn status(c: &Connection) -> Result<Value> {
    let mut stmt=c.prepare("SELECT ip,blocked_until FROM login_sources WHERE blocked_until>unixepoch() ORDER BY blocked_until DESC")?;
    let blocks = stmt
        .query_map([], |r| {
            Ok(json!({"ip":r.get::<_,String>(0)?,"until":r.get::<_,i64>(1)?}))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut stmt = c.prepare("SELECT ip FROM login_trusted ORDER BY ip")?;
    let trusted = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"blocked":blocks,"trusted":trusted}))
}

pub fn manage(c: &Connection, admin: &str, raw: &str, trust: Option<bool>) -> Result<()> {
    let addr = raw
        .trim()
        .parse::<IpAddr>()
        .map_err(|_| Error::invalid("请输入单个 IPv4 或 IPv6 地址"))?
        .to_canonical();
    if addr.is_multicast() || addr.is_unspecified() {
        return Err(Error::invalid("请输入有效的来源 IP"));
    }
    let ip = addr.to_string();
    let action = match trust {
        Some(true) => {
            if c.query_row("SELECT count(*)>=32 FROM login_trusted", [], |r| {
                r.get::<_, bool>(0)
            })? {
                return Err(Error::invalid("最多添加 32 个可信 IP"));
            }
            c.execute("INSERT OR IGNORE INTO login_trusted(ip) VALUES(?)", [&ip])?;
            c.execute("UPDATE login_sources SET blocked_until=0 WHERE ip=?", [&ip])?;
            "login_trust"
        }
        Some(false) => {
            c.execute("DELETE FROM login_trusted WHERE ip=?", [&ip])?;
            "login_untrust"
        }
        None => {
            c.execute("DELETE FROM login_sources WHERE ip=?", [&ip])?;
            c.execute("DELETE FROM login_puzzles WHERE ip=?", [&ip])?;
            "login_unban"
        }
    };
    audit(c, admin, action, &ip, "success")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{auth, db::Db};
    use axum::extract::{ConnectInfo, State};

    #[test]
    fn only_local_http_uses_the_last_forwarded_address() {
        let mut h = HeaderMap::new();
        h.insert(
            "x-forwarded-for",
            "192.0.2.3, ::ffff:198.51.100.4".parse().unwrap(),
        );
        let mut peer = Peer {
            address: "127.0.0.1".parse().unwrap(),
            local_http: true,
        };
        assert_eq!(peer.source(&h), "198.51.100.4");
        peer.local_http = false;
        assert_eq!(peer.source(&h), "127.0.0.1");
        peer.address = "2001:db8::2".parse().unwrap();
        assert_eq!(peer.source(&h), "2001:db8::2");
        peer.local_http = true;
        assert_eq!(peer.source(&h), "2001:db8::2");
        peer.address = "::1".parse().unwrap();
        assert_eq!(peer.source(&h), "198.51.100.4");
        h.append("x-forwarded-for", "192.0.2.7".parse().unwrap());
        assert_eq!(peer.source(&h), "::1");
        h.insert("x-forwarded-for", "unknown".parse().unwrap());
        assert_eq!(peer.source(&h), "::1");
    }

    #[tokio::test]
    async fn challenge_and_ip_lifecycle() -> Result<()> {
        let path = std::env::temp_dir().join(format!("ag-login-{}", auth::secret()));
        let db = Db::open(&path)?;
        auth::bootstrap(&db).await?;
        let password = std::fs::read_to_string(path.join("initial_admin_password"))?;
        let ip = "192.0.2.13";
        let other = "192.0.2.14";
        let answer = db
            .run(move |c| {
                for _ in 0..2 {
                    assert!(matches!(failed(c, ip, "admin", None)?, Denial::Credentials));
                }
                assert!(matches!(failed(c, ip, "admin", None)?, Denial::Puzzle(..)));
                failed(c, other, "admin", None)?;
                let (id, x) = c.query_row("SELECT id,x FROM login_puzzles", [], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, u16>(1)?))
                })?;
                assert!(check(c, other, "admin", None, false)?.is_none());
                assert!(
                    check(c, ip, "admin", Some(Answer { id: id.clone(), x }), false)?.is_none()
                );
                assert!(matches!(
                    check(c, ip, "admin", Some(Answer { id, x }), false)?,
                    Some(Denial::Puzzle(..))
                ));
                c.execute("UPDATE login_puzzles SET expires=0", [])?;
                assert!(matches!(
                    check(c, ip, "admin", None, false)?,
                    Some(Denial::Puzzle(..))
                ));
                Ok(c.query_row("SELECT id,x FROM login_puzzles", [], |r| {
                    Ok(json!({"id":r.get::<_,String>(0)?,"x":r.get::<_,i64>(1)?}))
                })?)
            })
            .await?;
        let input = serde_json::from_value(
            json!({"username":"admin","password":password.trim(),"puzzle":answer}),
        )
        .unwrap();
        let peer = Peer {
            address: "127.0.0.1".parse().unwrap(),
            local_http: true,
        };
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", ip.parse().unwrap());
        let response = auth::login(
            State(db.clone()),
            ConnectInfo(peer),
            headers,
            Json(input),
        )
        .await?;
        assert_eq!(response.status(), StatusCode::OK);
        db.run(move |c| {
            assert_eq!(
                c.query_row("SELECT count(*) FROM login_sources", [], |r| r.get::<_, i64>(0))?,
                1
            );
            assert_eq!(
                c.query_row("SELECT ip FROM login_sources", [], |r| r.get::<_, String>(0))?,
                other
            );
            Ok(())
        })
        .await?;

        let direct = Peer {
            address: other.parse().unwrap(),
            local_http: false,
        };
        let input = serde_json::from_value(json!({"username":"admin","password":password.trim()}))
            .unwrap();
        let response = auth::login(
            State(db.clone()),
            ConnectInfo(direct),
            HeaderMap::new(),
            Json(input),
        )
        .await?;
        assert_eq!(response.status(), StatusCode::OK);
        db.run(move |c| {
            assert_eq!(
                c.query_row("SELECT count(*) FROM login_sources", [], |r| r.get::<_, i64>(0))?,
                0
            );
            for duration in [900, 1800, 3600, 3600] {
                for _ in 0..4 {
                    failed(c, ip, "admin", None)?;
                }
                assert!(matches!(failed(c,ip,"admin",None)?,Denial::Blocked(s) if s==duration));
                assert!(matches!(
                    check(c, ip, "admin", None, false)?,
                    Some(Denial::Blocked(_))
                ));
                assert!(check(c, other, "admin", None, false)?.is_none());
                c.execute("UPDATE login_sources SET blocked_until=0", [])?;
            }
            manage(c, "admin", ip, None)?;
            assert!(check(c, ip, "admin", None, false)?.is_none());
            for _ in 0..4 {
                failed(c, ip, "admin", None)?;
            }
            assert!(matches!(failed(c, ip, "admin", None)?, Denial::Blocked(900)));
            manage(c, "admin", ip, None)?;
            assert!(check(c, ip, "admin", None, false)?.is_none());
            manage(c, "admin", ip, Some(true))?;
            for _ in 0..5 {
                failed(c, ip, "admin", None)?;
            }
            assert!(matches!(
                check(c, ip, "admin", None, false)?,
                Some(Denial::Puzzle(..))
            ));
            assert!(status(c)?["blocked"].as_array().unwrap().is_empty());
            Ok(())
        })
        .await?;
        drop(db);
        std::fs::remove_dir_all(path)?;
        Ok(())
    }
}

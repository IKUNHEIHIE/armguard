use crate::{
    db::{audit, Db},
    error::{ok, Api, Error, Result},
    login_guard::{self, Peer},
};
use argon2::{password_hash::SaltString, Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use axum::{
    extract::{ConnectInfo, Request, State},
    http::{header, StatusCode as S},
    middleware::Next,
    response::{IntoResponse, Response},
    Extension, Json,
};
use rand_core::{OsRng, RngCore};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, os::unix::fs::OpenOptionsExt};
use tokio::sync::Semaphore;

const INITIAL: &str = "initial_admin_password";
const PENDING: &str = "initial_password_pending";

pub fn needs_password_change(root: &std::path::Path) -> bool {
    root.join(INITIAL).is_file() || root.join(PENDING).is_file()
}

// Keep the onboarding reminder independent of the one-time plaintext copy.
fn hide_initial(root: &std::path::Path) -> Result<()> {
    let file = root.join(INITIAL);
    if file.try_exists()? {
        if !root.join(PENDING).try_exists()? {
            fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(root.join(PENDING))?;
        }
        fs::remove_file(file)?;
    }
    Ok(())
}

fn clear_initial(root: &std::path::Path) {
    for name in [INITIAL, PENDING] {
        if let Err(e) = fs::remove_file(root.join(name)) {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("initial password cleanup: {e}");
            }
        }
    }
}

static KDF: Semaphore = Semaphore::const_new(1);
const LOGIN_ERROR: Error = Error(S::UNAUTHORIZED, "账号、密码或动态码错误");
const UNAUTH: Error = Error(S::UNAUTHORIZED, "请重新登录");
const LOCKED: Error = Error(S::TOO_MANY_REQUESTS, "登录暂时锁定，请稍后重试");

#[derive(Clone)]
pub struct User {
    pub id: i64,
    pub name: String,
    role: String,
    totp: bool,
    digest: Vec<u8>,
}
impl User {
    fn public(&self) -> Value {
        json!({"id":self.id,"username":self.name,"role":self.role,"totp_enabled":self.totp})
    }
    pub fn admin(&self) -> Result<()> {
        if self.role == "admin" {
            Ok(())
        } else {
            Err(Error(S::FORBIDDEN, "仅限管理员"))
        }
    }
}

pub fn secret() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for b in bytes {
        write!(&mut out, "{b:02x}").unwrap();
    }
    out
}
fn hash(password: &str) -> Result<String> {
    Argon2::default()
        .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))
        .map(|h| h.to_string())
        .map_err(Error::internal)
}
fn valid(hash: &str, password: &str) -> Result<bool> {
    let parsed = PasswordHash::new(hash).map_err(Error::internal)?;
    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok())
}
fn digest(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

// Only the browser's explicit restore request can resume a session. Normal
// APIs still require a bearer token, never an ambient cookie. Bind the
// in-memory bearer to the exact origin (cookies do not distinguish ports).
struct BrowserSession<'a> {
    origin: &'a str,
    name: String,
    secure: bool,
}

impl<'a> BrowserSession<'a> {
    fn from_headers(headers: &'a axum::http::HeaderMap) -> Option<Self> {
        if headers.get("x-mintpanel-session")? != "1"
            || headers.get("sec-fetch-site").is_some_and(|v| v != "same-origin")
        {
            return None;
        }
        let origin = headers.get(header::ORIGIN)?.to_str().ok()?;
        let uri = origin.parse::<axum::http::Uri>().ok()?;
        let secure = uri.scheme_str()? == "https";
        if !secure && !(uri.scheme_str()? == "http"
            && matches!(uri.host()?, "localhost" | "127.0.0.1" | "[::1]"))
        {
            return None;
        }
        let prefix = if secure { "__Secure-" } else { "" };
        let port = uri.port_u16().unwrap_or(if secure { 443 } else { 80 });
        Some(Self { origin, name: format!("{prefix}mp_session_{port}"), secure })
    }

    fn bearer(&self, seed: &str) -> String {
        let mut hash = Sha256::new();
        hash.update(b"mintpanel-browser-v1:");
        hash.update(seed.as_bytes());
        hash.update(self.origin.as_bytes());
        format!("{:x}", hash.finalize())
    }

    fn read(&self, headers: &axum::http::HeaderMap) -> Option<String> {
        for value in headers.get_all(header::COOKIE) {
            for pair in value.to_str().ok()?.split(';') {
                if let Some((name, seed)) = pair.trim().split_once('=') {
                    if name == self.name && seed.len() == 64 && seed.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Some(self.bearer(seed));
                    }
                }
            }
        }
        None
    }

    fn set(&self, res: &mut Response, seed: &str, ttl: i64) -> Result<()> {
        let secure = if self.secure { "; Secure" } else { "" };
        let cookie = format!(
            "{}={seed}; Path=/api/v1/auth/; HttpOnly{secure}; SameSite=Strict; Max-Age={ttl}",
            self.name
        );
        res.headers_mut().append(header::SET_COOKIE, cookie.parse().map_err(Error::internal)?);
        Ok(())
    }
}

fn signed_out(headers: &axum::http::HeaderMap, key: &[u8]) -> Result<Response> {
    let mut res = ok(Value::Null)?.into_response();
    if let Some(browser) = BrowserSession::from_headers(headers) {
        // Another tab may already have signed in as a different user.
        if browser.read(headers).is_some_and(|token| digest(&token) == key) {
            browser.set(&mut res, "", 0)?;
        }
    }
    Ok(res)
}

pub async fn restore(State(db): State<Db>, headers: axum::http::HeaderMap) -> Api {
    let Some(token) = BrowserSession::from_headers(&headers).and_then(|b| b.read(&headers)) else {
        return ok(Value::Null);
    };
    let user = match authenticate(&db, &token).await {
        Ok(user) => user,
        Err(Error(S::UNAUTHORIZED, _)) => return ok(Value::Null),
        Err(e) => return Err(e),
    };
    let mut public = user.public();
    if user.role == "admin" {
        public["initial_password"] = json!(needs_password_change(&db.root));
    }
    // Do not issue a new session or renew the cookie on a page load.
    ok(json!({"token":token,"user":public}))
}

// Local maintenance only. Never accept credentials on the process command line.
pub fn reset_admin(root: &std::path::Path) -> Result<()> {
    let mut password = String::new();
    std::io::stdin().read_line(&mut password)?;
    let password = password.trim_end_matches(['\r', '\n']);
    if !(12..=256).contains(&password.len()) {
        return Err(Error::invalid("密码需为 12 至 256 字节"));
    }
    let h = hash(password)?;
    let mut c = rusqlite::Connection::open_with_flags(
        root.join("panel.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    c.busy_timeout(std::time::Duration::from_secs(5))?;
    c.execute_batch("PRAGMA trusted_schema=OFF;")?;
    let tx = c.transaction()?;
    if tx.execute("UPDATE users SET password_hash=?,failures=0,locked_until=0 WHERE username='admin' AND role='admin' AND enabled=1",[h])?!=1{
        return Err(Error::invalid("未找到可用管理员"))
    }
    tx.execute_batch("DELETE FROM sessions WHERE user_id=(SELECT id FROM users WHERE username='admin');
        DELETE FROM factors WHERE pending_session IS NOT NULL AND user_id=(SELECT id FROM users WHERE username='admin');")?;
    audit(&tx, "root", "password_reset", "admin", "success")?;
    tx.commit()?;
    clear_initial(root);
    Ok(())
}

pub fn unlock_login(root: &std::path::Path) -> Result<()> {
    let mut c = rusqlite::Connection::open_with_flags(
        root.join("panel.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    c.busy_timeout(std::time::Duration::from_secs(5))?;
    c.execute_batch("PRAGMA trusted_schema=OFF;")?;
    let tx = c.transaction()?;
    tx.execute("UPDATE users SET failures=0,locked_until=0", [])?;
    tx.execute("DELETE FROM login_sources", [])?;
    audit(&tx, "root", "login_unlock", "all", "success")?;
    tx.commit()?;
    Ok(())
}

pub fn disable_admin_2fa(root: &std::path::Path) -> Result<bool> {
    let mut c = rusqlite::Connection::open_with_flags(
        root.join("panel.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    c.busy_timeout(std::time::Duration::from_secs(5))?;
    c.execute_batch("PRAGMA trusted_schema=OFF;")?;
    let tx = c.transaction()?;
    let removed = tx.execute(
        "DELETE FROM factors WHERE user_id=(SELECT id FROM users WHERE username='admin' AND role='admin')",
        [],
    )?;
    audit(&tx, "root", "factor_disable", "admin", "success")?;
    tx.commit()?;
    Ok(removed > 0)
}

pub async fn bootstrap(db: &Db) -> Result<()> {
    let root = db.root.clone();
    let file = db.root.join(INITIAL);
    db.run(move |c| {
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !tx.query_row("SELECT EXISTS(SELECT 1 FROM users)", [], |r| {
            r.get::<_, bool>(0)
        })? {
            let password = secret();
            let h = hash(&password)?;
            let mut f = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&file)?;
            writeln!(f, "{password}")?;
            f.sync_all()?;
            tx.execute(
                "INSERT INTO users(username,password_hash,role) VALUES('admin',?,'admin')",
                [h],
            )?;
            audit(&tx, "admin", "bootstrap", "admin", "success")?;
        } else if file.is_file() && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM audit WHERE username='admin' AND action='login' AND status='success')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            // Upgrades from versions that kept the file until password change.
            hide_initial(&root)?;
        }
        tx.execute("DELETE FROM sessions WHERE expires_at<=unixepoch()", [])?;
        tx.commit()?;
        Ok(())
    })
    .await
}

#[derive(Deserialize)]
pub struct Credentials {
    username: String,
    password: String,
    #[serde(default)]
    code: String,
    puzzle: Option<login_guard::Answer>,
    #[serde(default)]
    refresh: bool,
    #[serde(default)]
    new_form: bool,
}

pub async fn login(
    State(db): State<Db>,
    ConnectInfo(peer): ConnectInfo<Peer>,
    headers: axum::http::HeaderMap,
    Json(input): Json<Credentials>,
) -> Result<Response> {
    if input.code.len() > 64 || input.username.len() > 64 || input.password.len() > 256 {
        return Err(LOGIN_ERROR);
    }
    // A single KDF at a time keeps memory bounded on small boards.
    let permit = KDF
        .try_acquire()
        .map_err(|_| Error(S::TOO_MANY_REQUESTS, "请稍后重试"))?;
    let name = input.username;
    let lookup = name.clone();
    let ip = peer.source(&headers);
    let source = ip.clone();
    let account = db
        .run(move |c| {
            let tx = c.transaction()?;
            // A fresh browser form has no prior puzzle after a reload. Offer one
            // without charging another failure; credentials still cannot pass.
            let request_puzzle = input.refresh || (input.new_form && input.puzzle.is_none());
            if let Some(denied) =
                login_guard::check(&tx, &source, &lookup, input.puzzle, request_puzzle)?
            {
                tx.commit()?;
                return Ok(Err(denied));
            }
            if input.refresh {
                return Ok(Err(login_guard::Denial::Credentials));
            }
            let account = tx
                .query_row(
                    "SELECT id,password_hash,role FROM users WHERE username=? AND enabled=1",
                    [&lookup],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    },
                )
                .optional()?;
            if let Some(account) = account {
                tx.commit()?;
                return Ok(Ok(account));
            }
            let denied = login_guard::failed(&tx, &source, &lookup, None)?;
            tx.commit()?;
            Ok(Err(denied))
        })
        .await?;
    let (id, h, role) = match account {
        Ok(account) => account,
        Err(denied) => return Ok(denied.into_response()),
    };
    let (verified, h, _permit) =
        tokio::task::spawn_blocking(move || valid(&h, &input.password).map(|v| (v, h, permit)))
            .await
            .map_err(Error::internal)??;
    let persistence = BrowserSession::from_headers(&headers);
    let seed = secret();
    let token = persistence.as_ref().map_or_else(|| seed.clone(), |b| b.bearer(&seed));
    let user = User {
        id,
        name,
        role,
        digest: digest(&token),
        totp: false,
    };
    let mut public = user.public();
    let agent = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let browser = ["Edg", "Firefox", "Chrome", "Safari", "curl"]
        .into_iter()
        .find(|n| agent.contains(n))
        .unwrap_or("其他客户端");
    let device = ["Android", "iPhone", "iPad", "Windows", "Macintosh", "Linux"]
        .into_iter()
        .find(|n| agent.contains(n))
        .unwrap_or("其他设备");
    let client = format!("{browser} / {device}");
    let root = db.root.clone();
    let outcome=db.run(move|c|{
        let tx=c.transaction()?;
        let (ttl,failures,lock,single)=tx.query_row("SELECT ttl_minutes*60,max_failures-1,lock_minutes*60,single_session FROM security_policy WHERE singleton=1",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,bool>(3)?)))?;
        let active=has_factor(&tx,id)?;
        let accepted=verified && (!active || check_factor(&tx,id,&input.code,true)?);
        if !accepted {
            // A distributed burst requires a puzzle on other IPs, not a hard
            // account lock that would prevent the owner from signing in.
            tx.execute("UPDATE users SET failures=CASE WHEN failures>=?1 THEN 0 ELSE failures+1 END,
                locked_until=CASE WHEN failures>=?1 THEN unixepoch()+?2 ELSE locked_until END WHERE id=?3",params![failures,lock,id])?;
            audit(&tx,&user.name,"login",&ip,"failed")?;
            let denied=login_guard::failed(&tx,&ip,&user.name,None)?;
            tx.commit()?;
            return Ok(Err(denied));
        }
        if tx.execute("UPDATE users SET failures=0,locked_until=0 WHERE id=? AND password_hash=? AND enabled=1",params![id,h])? !=1 {return Err(LOGIN_ERROR);}
        tx.execute("DELETE FROM sessions WHERE expires_at<=unixepoch()",[])?;
        if single{tx.execute("DELETE FROM sessions WHERE user_id=?",[id])?;}
        tx.execute("INSERT INTO sessions(digest,user_id,expires_at,client,created_at) VALUES(?,?,unixepoch()+?,?,unixepoch())",params![user.digest,id,ttl,client])?;
        tx.execute("DELETE FROM login_sources WHERE ip=?",[&ip])?;
        tx.execute("DELETE FROM login_puzzles WHERE ip=?",[&ip])?;
        audit(&tx,&user.name,"login",&ip,"success")?;
        let enabled=has_factor(&tx,id)?;
        tx.commit()?;
        if user.name == "admin" && user.role == "admin" {
            hide_initial(&root)?;
        }
        Ok(Ok((ttl,enabled)))
    }).await?;
    let (ttl, totp) = match outcome {
        Ok(session) => session,
        Err(denied) => return Ok(denied.into_response()),
    };
    public["totp_enabled"] = json!(totp);
    if public["role"] == "admin" {
        public["initial_password"] = json!(needs_password_change(&db.root));
    }
    let mut res = ok(json!({"token":token,"expires_in":ttl,"user":public}))?.into_response();
    if let Some(browser) = persistence {
        browser.set(&mut res, &seed, ttl)?;
    }
    Ok(res)
}

pub async fn require_user(
    State(db): State<Db>,
    mut request: Request,
    next: Next,
) -> Result<Response> {
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .filter(|t| t.len() == 64)
        .ok_or(UNAUTH)?;
    let user = authenticate(&db, token).await?;
    request.extensions_mut().insert(user);
    Ok(next.run(request).await)
}

pub async fn authenticate(db: &Db, token: &str) -> Result<User> {
    if token.len() != 64 {
        return Err(UNAUTH);
    }
    let key = digest(token);
    db.run(move |c| {
        c.query_row(
            "SELECT u.id,u.username,u.role,EXISTS(SELECT 1 FROM factors f WHERE f.user_id=u.id AND f.pending_session IS NULL) FROM sessions s JOIN users u ON s.user_id=u.id
             WHERE s.digest=? AND s.expires_at>unixepoch() AND u.enabled=1",
            [&key],
            |r| {
                Ok(User {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    role: r.get(2)?,
                    totp:r.get(3)?,
                    digest: key.clone(),
                })
            },
        )
        .optional()?
        .ok_or(UNAUTH)
    })
    .await
}
pub async fn user_info(Extension(user): Extension<User>) -> Api {
    ok(user.public())
}

pub async fn create_viewer(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Json(data): Json<Credentials>,
) -> Api {
    user.admin()?;
    if !(1..=48).contains(&data.username.len())
        || !data
            .username
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || !(12..=256).contains(&data.password.len())
    {
        return Err(Error::invalid("请检查账户名称和密码长度"));
    }
    let permit = KDF.try_acquire().map_err(|_| LOCKED)?;
    let h = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        hash(&data.password)
    })
    .await
    .map_err(Error::internal)??;
    db.run(move|c|{
        let tx=c.transaction()?;
        if tx.execute("INSERT INTO users(username,password_hash,role) VALUES(?,?,'readonly') ON CONFLICT(username) DO NOTHING",params![data.username,h])?==0{
            return Err(Error(S::CONFLICT,"用户已存在"));
        }
        audit(&tx,&user.name,"create_viewer",&data.username,"success")?;
        tx.commit()?;
        Ok(())
    }).await?;
    ok(Value::Null)
}

pub async fn logout(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    headers: axum::http::HeaderMap,
) -> Result<Response> {
    let key = user.digest.clone();
    db.run(move |c| {
        let tx = c.transaction()?;
        tx.execute("DELETE FROM sessions WHERE digest=?", [user.digest])?;
        audit(&tx, &user.name, "logout", "", "success")?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    signed_out(&headers, &key)
}

#[derive(Deserialize)]
pub struct Change {
    current_password: String,
    new_password: String,
}
pub async fn change_password(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    headers: axum::http::HeaderMap,
    Json(change): Json<Change>,
) -> Result<Response> {
    if !(12..=256).contains(&change.new_password.len())
        || change.current_password.len() > 256
        || change.current_password == change.new_password
    {
        return Err(Error::invalid("新密码须与原密码不同，长度 12 至 256 字节"));
    }
    let permit = KDF.try_acquire().map_err(|_| LOCKED)?;
    let id = user.id;
    let old = db
        .run(move |c| {
            Ok(
                c.query_row("SELECT password_hash FROM users WHERE id=?", [id], |r| {
                    r.get::<_, String>(0)
                })?,
            )
        })
        .await?;
    let (old, new, _permit) = tokio::task::spawn_blocking(move || {
        if !valid(&old, &change.current_password)? {
            return Err(Error(S::FORBIDDEN, "当前密码错误"));
        }
        Ok((old, hash(&change.new_password)?, permit))
    })
    .await
    .map_err(Error::internal)??;
    let initial = user.name == "admin";
    db.run(move |c| {
        let tx = c.transaction()?;
        if tx.execute(
            "UPDATE users SET password_hash=? WHERE id=? AND password_hash=?",
            params![new, id, old],
        )? != 1
        {
            return Err(UNAUTH);
        }
        tx.execute("DELETE FROM sessions WHERE user_id=?", [id])?;
        audit(&tx, &user.name, "password_changed", "", "success")?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    if initial {
        clear_initial(&db.root);
    }
    signed_out(&headers, &user.digest)
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum SecurityChange {
    TabTitle {
        title: String,
    },
    Policy {
        ttl_minutes: i64,
        max_failures: i64,
        lock_minutes: i64,
        single_session: bool,
    },
    Revoke,
    Unban {
        ip: String,
    },
    Trust {
        ip: String,
        enabled: bool,
    },
    Device {
        key: String,
    },
    Viewer {
        username: String,
        enabled: bool,
    },
    Entry {
        path: String,
    },
}
pub async fn security(State(db): State<Db>, Extension(user): Extension<User>) -> Api {
    user.admin()?;
    let entry_path = crate::entry::read_entry(&db.root);
    let info=db.run(move |c|{
        let mut data=c.query_row("SELECT ttl_minutes,max_failures,lock_minutes,single_session FROM security_policy WHERE singleton=1",[],|r|Ok(json!({
            "ttl_minutes":r.get::<_,i64>(0)?,"max_failures":r.get::<_,i64>(1)?,"lock_minutes":r.get::<_,i64>(2)?,"single_session":r.get::<_,bool>(3)?
        })))?;
        data["totp"]=json!(has_factor(c,user.id)?);
        data["entry_path"]=json!(entry_path);
        data["login_guard"]=login_guard::status(c)?;
        let mut devices=c.prepare("SELECT lower(hex(substr(digest,1,10))),client,created_at,expires_at,digest=? FROM sessions WHERE user_id=? AND expires_at>unixepoch() ORDER BY rowid DESC LIMIT 50")?;
        data["devices"]=json!(devices.query_map(params![user.digest,user.id],|r|Ok(json!({"key":r.get::<_,String>(0)?,"client":r.get::<_,String>(1)?,"since":r.get::<_,i64>(2)?,"until":r.get::<_,i64>(3)?,"current":r.get::<_,bool>(4)?})))?.collect::<rusqlite::Result<Vec<_>>>()?);
        data["expires"]=json!(c.query_row("SELECT expires_at FROM sessions WHERE digest=?",[user.digest],|r|r.get::<_,i64>(0)).optional()?.ok_or(UNAUTH)?);
        data["sessions"]=json!(c.query_row("SELECT count(*) FROM sessions WHERE user_id=? AND expires_at>unixepoch()",[user.id],|r|r.get::<_,i64>(0))?);
        let mut list=c.prepare("SELECT username,enabled,locked_until,(SELECT count(*) FROM sessions WHERE user_id=users.id AND expires_at>unixepoch()) FROM users WHERE role='readonly' ORDER BY username")?;
        let viewers=list.query_map([],|r|Ok(json!({"username":r.get::<_,String>(0)?,"enabled":r.get::<_,bool>(1)?,"locked_until":r.get::<_,i64>(2)?,"sessions":r.get::<_,i64>(3)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
        data["viewers"]=json!(viewers);
        Ok(data)
    }).await?;
    ok(info)
}
pub async fn update_security(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    headers: axum::http::HeaderMap,
    Json(change): Json<SecurityChange>,
) -> Result<Response> {
    use axum::response::IntoResponse as _;
    user.admin()?;
    if let SecurityChange::Entry { path } = change {
        let trimmed = path.trim().trim_matches('/');
        let next_slug = if trimmed.is_empty() {
            None
        } else if trimmed.eq_ignore_ascii_case("random") {
            Some(secret()[..8].to_owned())
        } else {
            if !crate::entry::valid_slug(trimmed) {
                return Err(Error::invalid(
                    "安全入口需为 4 至 32 位字母、数字、下划线或短横线，且不能与内置路由冲突",
                ));
            }
            Some(trimmed.to_owned())
        };
        let target_label = if next_slug.is_some() {
            "enabled"
        } else {
            "off"
        };
        let root = db.root.clone();
        let selected = next_slug.clone();
        db.run(move |c| {
            let tx = c.transaction()?;
            if !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE digest=? AND expires_at>unixepoch())",
                [&user.digest],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(UNAUTH);
            }
            crate::entry::write_entry(&root, selected.as_deref()).map_err(Error::internal)?;
            audit(&tx, &user.name, "entry_update", target_label, "success")?;
            tx.commit()?;
            Ok(())
        })
        .await?;
        let is_https = headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("https"))
            || headers
                .get(header::ORIGIN)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("https://"))
            || headers
                .get(header::REFERER)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("https://"));
        let set_cookie = crate::entry::cookie_header(&db.root, next_slug.as_deref(), is_https)
            .map_err(Error::internal)?;
        let mut res = Json(json!({
            "code": 0,
            "message": "ok",
            "data": { "entry_path": next_slug }
        }))
        .into_response();
        if let Ok(v) = axum::http::HeaderValue::from_str(&set_cookie) {
            res.headers_mut().insert(header::SET_COOKIE, v);
        }
        return Ok(res);
    }
    db.run(move |c|{
        let tx=c.transaction()?;
        if !tx.query_row("SELECT EXISTS(SELECT 1 FROM sessions WHERE digest=? AND expires_at>unixepoch())",[&user.digest],|r|r.get::<_,bool>(0))?{return Err(UNAUTH)}
        match change{
            SecurityChange::Entry{..}=>unreachable!(),
            SecurityChange::TabTitle{title}=>{
                let title=title.trim();
                if title.encode_utf16().count()>48 || title.chars().any(|ch| ch.is_control() ||
                    matches!(ch, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')) {
                    return Err(Error::invalid("标签页名称限 48 个字符，请勿使用换行或控制字符"))
                }
                tx.execute("UPDATE panel_settings SET tab_title=? WHERE singleton=1",[title])?;
                audit(&tx,&user.name,"tab_title",if title.is_empty() {"default"} else {"custom"},"success")?;
            }
            SecurityChange::Unban{ip}=>login_guard::manage(&tx,&user.name,&ip,None)?,
            SecurityChange::Trust{ip,enabled}=>login_guard::manage(&tx,&user.name,&ip,Some(enabled))?,
            SecurityChange::Policy{ttl_minutes,max_failures,lock_minutes,single_session}=>{
                if !(5..=4320).contains(&ttl_minutes)||!(3..=10).contains(&max_failures)||!(1..=60).contains(&lock_minutes){
                    return Err(Error::invalid("安全策略参数超出范围"))
                }
                tx.execute("UPDATE security_policy SET ttl_minutes=?,max_failures=?,lock_minutes=?,single_session=? WHERE singleton=1",params![ttl_minutes,max_failures,lock_minutes,single_session])?;
                tx.execute("UPDATE sessions SET expires_at=min(expires_at,unixepoch()+?)",[ttl_minutes*60])?;
                if single_session{
                    tx.execute("DELETE FROM sessions WHERE digest<>? AND (user_id=? OR rowid NOT IN (SELECT max(rowid) FROM sessions GROUP BY user_id))",params![user.digest,user.id])?;
                }
                audit(&tx,&user.name,"security_update",&format!("{ttl_minutes} min / {max_failures} / {lock_minutes} min / single={single_session}"),"success")?;
            }
            SecurityChange::Device{key}=>{
                if tx.execute("DELETE FROM sessions WHERE user_id=? AND digest<>? AND lower(hex(substr(digest,1,10)))=?",params![user.id,user.digest,key])?!=1{return Err(Error::invalid("会话已结束或为当前设备"))}
                audit(&tx,&user.name,"session_revoke","device","success")?;
            }
            SecurityChange::Revoke=>{
                tx.execute("DELETE FROM sessions WHERE user_id=? AND digest<>?",params![user.id,user.digest])?;
                audit(&tx,&user.name,"session_revoke",&user.name,"success")?;
            }
            SecurityChange::Viewer{username,enabled}=>{
                if tx.execute("UPDATE users SET enabled=? WHERE role='readonly' AND username=?",params![enabled,username])?!=1{return Err(Error::invalid("只允许管理现有只读账号"))}
                if !enabled{tx.execute("DELETE FROM sessions WHERE user_id=(SELECT id FROM users WHERE username=?)",[&username])?;}
                audit(&tx,&user.name,"viewer_toggle",&format!("{username} enabled={enabled}"),"success")?;
            }
        }
        tx.commit()?;
        Ok(())
    }).await?;
    Ok(ok(Value::Null)?.into_response())
}

fn has_factor(c: &rusqlite::Connection, id: i64) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM factors WHERE user_id=? AND pending_session IS NULL)",
        [id],
        |r| r.get(0),
    )?)
}
fn step(seed: Vec<u8>, code: &str, now: i64, previous: i64) -> Result<Option<i64>> {
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(None);
    }
    let otp =
        totp_rs::TOTP::new(totp_rs::Algorithm::SHA1, 6, 0, 30, seed).map_err(Error::internal)?;
    Ok([now / 30, now / 30 - 1, now / 30 + 1]
        .into_iter()
        .find(|t| *t > previous && otp.check(code, (*t * 30) as u64)))
}
fn check_factor(c: &rusqlite::Connection, id: i64, code: &str, recover: bool) -> Result<bool> {
    if recover
        && code.len() == 32
        && c.execute(
            "DELETE FROM factors WHERE user_id=? AND pending_session IS NULL AND recovery=?",
            params![id, digest(code)],
        )? == 1
    {
        c.execute("DELETE FROM sessions WHERE user_id=?", [id])?;
        c.execute("INSERT INTO audit(username,action,target,status) SELECT username,'factor_recovery','','success' FROM users WHERE id=?",[id])?;
        return Ok(true);
    }
    let (seed,last,now)=c.query_row("SELECT seed,last_step,unixepoch() FROM factors WHERE user_id=? AND pending_session IS NULL",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    if let Some(t) = step(seed, code, now, last)? {
        c.execute(
            "UPDATE factors SET last_step=? WHERE user_id=?",
            params![t, id],
        )?;
        return Ok(true);
    }
    Ok(false)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FactorRequest {
    action: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    code: String,
}
pub async fn factor(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Json(req): Json<FactorRequest>,
) -> Api {
    user.admin()?;
    if !matches!(req.action.as_str(), "begin" | "confirm" | "disable")
        || req.password.len() > 256
        || req.code.len() > 64
    {
        return Err(Error::invalid("无效操作"));
    }
    let _permit = KDF.try_acquire().map_err(|_| LOCKED)?;
    let answer=db.run(move|c|{
        let tx=c.transaction()?;
        let id=user.id;
        let hash=tx.query_row("SELECT password_hash FROM users u JOIN sessions s ON u.id=s.user_id WHERE u.id=? AND s.digest=? AND expires_at>unixepoch()",params![id,user.digest],|r|r.get::<_,String>(0)).optional()?.ok_or(UNAUTH)?;
        let active=has_factor(&tx,id)?;
        let denied=Error(S::FORBIDDEN,"密码或动态码无效，请使用新的动态码");
        if req.action!="confirm" && !valid(&hash,&req.password)? {
            tx.execute("DELETE FROM sessions WHERE digest=?",[&user.digest])?;
            audit(&tx,&user.name,"factor_check","","failed")?;
            tx.commit()?;
            return Err(UNAUTH)
        }
        let mut out=json!({});
        let event=match req.action.as_str(){
            "begin" if !active=>{
                let mut seed=vec![0u8;20];
                OsRng.fill_bytes(&mut seed);
                tx.execute("INSERT OR REPLACE INTO factors(user_id,seed,pending_session,expires) VALUES(?,?,?,unixepoch()+600)",params![id,seed,user.digest])?;
                out["secret"]=json!(totp_rs::Secret::Raw(seed).to_encoded().to_string());
                "factor_begin"
            },
            "confirm" if !active=>{
                let (seed,now)=tx.query_row("SELECT seed,unixepoch() FROM factors WHERE user_id=? AND pending_session=? AND expires>unixepoch()",params![id,user.digest],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or(Error::invalid("设置已失效，请重新绑定"))?;
                let t=step(seed,&req.code,now,-1)?.ok_or(denied)?;
                let recovery=secret()[..32].to_owned();
                tx.execute("UPDATE factors SET pending_session=NULL,expires=0,last_step=?,recovery=? WHERE user_id=?",params![t,digest(&recovery),id])?;
                out["recovery"]=json!(recovery);
                "factor_enable"
            },
            "disable" if active=>{
                if !check_factor(&tx,id,&req.code,false)?{
                    tx.execute("DELETE FROM sessions WHERE digest=?",[&user.digest])?;
                    audit(&tx,&user.name,"factor_check","","failed")?;
                    tx.commit()?;
                    return Err(UNAUTH)
                }
                tx.execute("DELETE FROM factors WHERE user_id=?",[id])?;
                "factor_disable"
            },
            _=>return Err(Error::invalid("双因素状态已变更，请刷新"))
        };
        if req.action!="begin"{tx.execute("DELETE FROM sessions WHERE user_id=? AND digest<>?",params![id,user.digest])?;}
        audit(&tx,&user.name,event,"","success")?;
        tx.commit()?;
        Ok(out)
    }).await?;
    ok(answer)
}

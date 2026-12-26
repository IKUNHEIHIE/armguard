//! Security entry path gate (e.g. `/ae0caa59`) to shield the panel from port scanners
//! and login brute-force attempts until a valid entry path has been visited.
use crate::auth;
use axum::{
    extract::{Request, State},
    http::{header, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};

const ENTRY_FILE: &str = "entry_path";
const SECRET_FILE: &str = ".entry_secret";
const COOKIE_NAME: &str = "ag_entry";
const RESERVED: &[&str] = &[
    "api",
    "healthz",
    "monitor",
    "files",
    "websites",
    "store",
    "docker",
    "databases",
    "terminal",
    "tasks",
    "backups",
    "host-security",
    "logs",
    "security",
    "account",
    "favicon.svg",
    "routes.json",
    "index.html",
];

pub fn valid_slug(slug: &str) -> bool {
    (4..=32).contains(&slug.len())
        && slug
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && !RESERVED.iter().any(|r| r.eq_ignore_ascii_case(slug))
}

fn load_or_create_secret(root: &Path) -> std::io::Result<String> {
    let path = root.join(SECRET_FILE);
    if let Ok(existing) = fs::read_to_string(&path) {
        let trimmed = existing.trim();
        if trimmed.len() >= 32 {
            return Ok(trimmed.to_owned());
        }
    }
    let val = auth::secret();
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&path)?;
    writeln!(f, "{val}")?;
    f.sync_all()?;
    Ok(val)
}

pub struct EntryGate {
    root: PathBuf,
    secret: String,
    force_gate: bool,
}

pub fn read_entry(root: &Path) -> Option<String> {
    let raw = fs::read_to_string(root.join(ENTRY_FILE)).ok()?;
    let slug = raw.trim().trim_matches('/');
    if valid_slug(slug) {
        Some(slug.to_owned())
    } else {
        None
    }
}

pub fn write_entry(root: &Path, slug: Option<&str>) -> std::io::Result<()> {
    let path = root.join(ENTRY_FILE);
    match slug {
        Some(s) => {
            let tmp = root.join(format!(".entry-{}", auth::secret()));
            let result = (|| {
                let mut f = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&tmp)?;
                writeln!(f, "{s}")?;
                f.sync_all()?;
                fs::rename(&tmp, &path)
            })();
            if result.is_err() {
                let _ = fs::remove_file(tmp);
            }
            result
        }
        None => match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        },
    }
}

fn token_for(secret: &str, slug: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"armguard-entry-v1:");
    h.update(slug.as_bytes());
    h.update(b":");
    h.update(secret.as_bytes());
    let bytes = h.finalize();
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn cookie_header(root: &Path, slug: Option<&str>, secure: bool) -> std::io::Result<String> {
    let sec = if secure { "; Secure" } else { "" };
    match slug {
        Some(s) => {
            let secret = load_or_create_secret(root)?;
            let token = token_for(&secret, s);
            Ok(format!(
                "{COOKIE_NAME}={token}; Path=/; HttpOnly{sec}; SameSite=Lax; Max-Age=2592000"
            ))
        }
        None => Ok(format!(
            "{COOKIE_NAME}=; Path=/; HttpOnly{sec}; SameSite=Lax; Max-Age=0"
        )),
    }
}

impl EntryGate {
    pub fn new(root: &Path, force_gate: bool) -> std::io::Result<Arc<Self>> {
        let secret = load_or_create_secret(root)?;
        Ok(Arc::new(Self {
            root: root.to_path_buf(),
            secret,
            force_gate,
        }))
    }

    fn current_slug(&self) -> Option<String> {
        read_entry(&self.root)
    }

    fn expected_token(&self, slug: &str) -> String {
        token_for(&self.secret, slug)
    }
}

fn ct_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.bytes().zip(b.bytes()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn has_valid_cookie(req: &Request, expected: &str) -> bool {
    for val in req.headers().get_all(header::COOKIE) {
        let Ok(raw) = val.to_str() else { continue };
        for pair in raw.split(';') {
            if let Some((k, v)) = pair.trim().split_once('=') {
                if k.trim() == COOKIE_NAME && ct_eq(v.trim(), expected) {
                    return true;
                }
            }
        }
    }
    false
}

pub async fn guard(State(gate): State<Arc<EntryGate>>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    if path == "/healthz" {
        return next.run(req).await;
    }
    let Some(slug) = gate.current_slug() else {
        return next.run(req).await;
    };
    if !gate.force_gate {
        let is_loopback_host = req
            .headers()
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|h| h.starts_with("127.0.0.1:") || h == "127.0.0.1");
        if is_loopback_host {
            return next.run(req).await;
        }
    }

    let token = gate.expected_token(&slug);
    let trimmed_path = path.trim_matches('/');
    if matches!(*req.method(), Method::GET | Method::HEAD) && trimmed_path == slug {
        let is_https = gate.force_gate
            || req
                .headers()
                .get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.eq_ignore_ascii_case("https"));
        let cookie = if is_https {
            format!(
                "{COOKIE_NAME}={token}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=2592000"
            )
        } else {
            format!("{COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000")
        };
        let mut res = StatusCode::FOUND.into_response();
        if let Ok(v) = HeaderValue::from_str(&cookie) {
            res.headers_mut().insert(header::SET_COOKIE, v);
        }
        res.headers_mut()
            .insert(header::LOCATION, HeaderValue::from_static("/"));
        return res;
    }

    if has_valid_cookie(&req, &token) {
        return next.run(req).await;
    }

    StatusCode::NOT_FOUND.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{middleware, routing::get, Router};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn validates_entry_slugs() {
        assert!(valid_slug("ae0caa59"));
        assert!(valid_slug("my_panel-01"));
        assert!(!valid_slug("abc"));
        assert!(!valid_slug("api"));
        assert!(!valid_slug("host-security"));
        assert!(!valid_slug("bad/path"));
    }

    async fn http_req(addr: std::net::SocketAddr, raw: &str) -> String {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        s.write_all(raw.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        let _ = s.read_to_end(&mut buf).await;
        String::from_utf8_lossy(&buf).into_owned()
    }

    #[tokio::test]
    async fn blocks_without_cookie_and_grants_access_via_entry_path() {
        let dir = std::env::temp_dir().join(format!("armguard-entry-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(ENTRY_FILE), "ae0caa59\n").unwrap();

        let gate = EntryGate::new(&dir, true).unwrap();
        let app = Router::new()
            .route("/", get(|| async { "panel-ok" }))
            .route("/healthz", get(|| async { "ok" }))
            .route(
                "/api/v1/auth/login",
                axum::routing::post(|| async { "login" }),
            )
            .layer(middleware::from_fn_with_state(gate, guard));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        // 1. Direct root and login are hidden with 404
        let r = http_req(
            addr,
            "GET / HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(r.starts_with("HTTP/1.1 404"), "unexpected: {r}");

        let r = http_req(
            addr,
            "POST /api/v1/auth/login HTTP/1.1\r\nHost: test\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(r.starts_with("HTTP/1.1 404"), "unexpected: {r}");

        // 2. /healthz remains reachable
        let r = http_req(
            addr,
            "GET /healthz HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(r.starts_with("HTTP/1.1 200"), "unexpected: {r}");

        // 3. Visiting /ae0caa59 sets cookie and redirects to /
        let r = http_req(
            addr,
            "GET /ae0caa59 HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(r.starts_with("HTTP/1.1 302"), "unexpected: {r}");
        let set_cookie = r
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("set-cookie:"))
            .expect("missing set-cookie");
        let cookie_pair = set_cookie
            .split_once(':')
            .unwrap()
            .1
            .trim()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        assert!(cookie_pair.starts_with("ag_entry="));

        // 4. Root succeeds with valid cookie
        let r = http_req(
            addr,
            &format!("GET / HTTP/1.1\r\nHost: test\r\nCookie: {cookie_pair}\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert!(
            r.starts_with("HTTP/1.1 200") && r.ends_with("panel-ok"),
            "unexpected: {r}"
        );

        // 5. Rotating entry_path immediately invalidates old cookie
        fs::write(dir.join(ENTRY_FILE), "11223344\n").unwrap();
        let r = http_req(
            addr,
            &format!("GET / HTTP/1.1\r\nHost: test\r\nCookie: {cookie_pair}\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert!(r.starts_with("HTTP/1.1 404"), "unexpected: {r}");

        task.abort();
        let _ = fs::remove_dir_all(&dir);
    }
}

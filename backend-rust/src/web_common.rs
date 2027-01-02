// Shared site model and validation for the two one-shot binaries.
#[path = "shared_443.rs"]
mod shared_443;
const DIR: &str = "/etc/nginx/armguard";
const ACME: &str = "/var/www/armguard-acme";
const POLICY: &str = "/etc/armguard-v1/web.json";
const PREFIX: &str = "# armguard-v1 ";
type Failure = (u16, &'static str);
type Result<T> = std::result::Result<T, Failure>;
const BAD: Failure = (400, "请检查域名、网站类型和内容");
const IO: Failure = (500, "网站配置读写失败，请检查服务日志");
const MISSING: Failure = (404, "未找到托管网站");
const CONFLICT: Failure = (409, "网站已变更，请刷新后重试");

#[derive(Serialize, Deserialize, Clone)]
struct Site {
    domain: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    aliases: Vec<String>,
    port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    upstream: Option<String>,
    enabled: bool,
    #[serde(default)]
    route: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rules: Option<protocol::SiteRules>,
    // Old plugins reject unknown keys in rules, but allow new site metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    nginx: Option<protocol::NginxOptions>,
    #[serde(default)]
    bundle: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remark: Option<String>,
    tls: bool,
    #[serde(default = "default_force_https")]
    force_https: bool,
    revision: String,
}

// Sites created before this setting always redirected once TLS was active.
fn default_force_https() -> bool {
    true
}

impl Site {
    fn is_proxy(&self) -> bool {
        self.upstream.is_some() || self.port.is_some()
    }
}

fn failure(e: io::Error) -> Failure {
    eprintln!("website operation: {e}");
    IO
}

fn revision() -> Result<String> {
    let id = fs::read_to_string("/proc/sys/kernel/random/uuid").map_err(failure)?;
    Ok(id.trim().to_owned())
}

fn path(domain: &str) -> String {
    format!("{DIR}/{domain}.conf")
}
fn issued(domain: &str) -> bool {
    Path::new(&format!("/etc/letsencrypt/live/{domain}/cert.pem")).is_file()
}

fn load(domain: &str) -> Result<Site> {
    let data = fs::read_to_string(path(domain)).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            MISSING
        } else {
            failure(e)
        }
    })?;
    let site: Site = serde_json::from_str(
        data.lines()
            .next()
            .and_then(|s| s.strip_prefix(PREFIX))
            .ok_or(IO)?,
    )
    .map_err(|_| IO)?;
    if site.domain != domain
        || !domain_valid(domain)
        || !protocol::aliases_valid(domain, &site.aliases)
        || site.revision.len() != 36
        || !site
            .revision
            .bytes()
            .all(|c| c.is_ascii_hexdigit() || c == b'-')
    {
        return Err(IO);
    }
    if let Some(root) = &site.root {
        validate_root(root)?;
        if site.bundle || site.is_proxy() {
            return Err(IO);
        }
    }
    Ok(site)
}

fn run(exe: &str, args: &[&str]) -> bool {
    Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn validated() -> bool {
    let Ok(out) = Command::new("/usr/sbin/nginx")
        .arg("-t")
        .stdin(Stdio::null())
        .output()
    else {
        return false;
    };
    let message = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() || message.contains("conflicting server name") {
        eprintln!("nginx check: {message}");
        return false;
    }
    true
}

fn reload() -> bool {
    run("/usr/bin/systemctl", &["reload", "nginx"])
}

fn text(exe: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn validate_root(path: &str) -> Result<()> {
    const INVALID: Failure = (400, "根目录无效，请检查路径和权限");
    let rel = path.strip_prefix("/www/wwwroot/").ok_or(INVALID)?;
    if rel.len() > 960
        || rel.split('/').count() > 16
        || !rel.split('/').all(|leaf| {
            leaf.len() <= 200
                && leaf
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && leaf
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
    {
        return Err(INVALID);
    }
    Ok(())
}

pub(crate) fn checked_site(domain: &str, revision: Option<&str>) -> Result<Site> {
    if !crate::domain_valid(domain) {
        return Err(crate::BAD);
    }
    let site = crate::load(domain)?;
    if Some(site.revision.as_str()) != revision || site.tls || !site.enabled {
        return Err(crate::CONFLICT);
    }
    Ok(site)
}

pub(crate) fn owners() -> Result<String> {
    crate::text(
        "/usr/bin/timeout",
        &["-k", "2", "4", "/usr/bin/ss", "-H", "-lntp", "sport = :443"],
    )
    .ok_or((502, "无法检查 443 端口占用"))
}

fn trusted(p: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    p.is_absolute()
        && p.ancestors().all(|a| {
            fs::symlink_metadata(a).is_ok_and(|m| {
                m.uid() == 0
                    && m.mode() & 0o022 == 0
                    && (m.is_dir() || (a == p && m.is_file() && m.nlink() == 1))
            })
        })
}

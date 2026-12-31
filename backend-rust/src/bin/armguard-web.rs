//! One bounded request from a systemd Unix socket. Never run commands supplied by clients.
#![forbid(unsafe_code)]
#[path = "../admin.rs"]
mod admin;
#[path = "../plugins.rs"]
mod plugins;
#[path = "../engine_status.rs"]
mod engine_status;
#[path = "../hosting_protocol.rs"]
mod protocol;
#[path = "../proxy_target.rs"]
mod proxy_target;
use proxy_target::Target;
#[path = "../panel_access.rs"]
mod panel_access;
#[path = "../site_root.rs"]
mod site_root;
#[path = "../site_rules.rs"]
mod site_rules;
#[path = "../static_site.rs"]
mod static_site;
use protocol::{domain_valid, Reply, Request};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, Read, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
};

const DIR: &str = "/etc/nginx/armguard";
const WWW: &str = "/var/www/armguard-sites";
const ACME: &str = "/var/www/armguard-acme";
const POLICY: &str = "/etc/armguard-v1/web.json";
const PREFIX: &str = "# armguard-v1 ";
type Failure = (u16, &'static str);
type Result<T> = std::result::Result<T, Failure>;
const BAD: Failure = (400, "请检查域名、网站类型和内容");
const IO: Failure = (500, "网站配置读写失败，请检查服务日志");
const MISSING: Failure = (404, "未找到托管网站");
const CONFLICT: Failure = (409, "网站已变更，请刷新后重试");

#[derive(Deserialize)]
struct Policy {
    panel: String,
    #[serde(default)]
    ports: Vec<u16>,
}

impl Policy {
    fn protected_domains(&self, entry: Option<String>) -> Result<Vec<String>> {
        let mut domains = Vec::new();
        if !self.panel.is_empty() {
            if !domain_valid(&self.panel) {
                return Err(IO);
            }
            domains.push(self.panel.clone());
        }
        if let Some(domain) = entry {
            if domain != self.panel {
                domains.push(domain);
            }
        }
        Ok(domains)
    }
}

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
    fn revision_content(&self) -> bool {
        !self.is_proxy() && self.root.is_none()
    }
    fn target(&self) -> Result<Option<Target>> {
        match (&self.upstream, self.port) {
            (Some(url), None) => Target::parse(url).map(Some),
            (None, Some(port)) => Target::parse(&format!("http://127.0.0.1:{port}")).map(Some),
            (None, None) => Ok(None),
            _ => Err(BAD),
        }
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
fn content(site: &Site) -> String {
    if site.bundle {
        format!("{WWW}/{}", site.revision)
    } else {
        format!("{WWW}/{}.html", site.revision)
    }
}
fn discard(site: &Site) {
    if site.bundle {
        let _ = fs::remove_dir_all(content(site));
    } else {
        let _ = fs::remove_file(content(site));
    }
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
        site_root::validate(root)?;
        if site.bundle || site.is_proxy() {
            return Err(IO);
        }
    }
    Ok(site)
}

fn body(site: &Site, proxy: Option<&str>) -> String {
    if !site.enabled {
        return "location / { return 404; }".into();
    }
    if let Some(proxy) = proxy {
        let extra = match site.route.as_deref() {
            Some("php") => "proxy_intercept_errors on; error_page 404 = /index.php;",
            Some("socket") => {
                r#"proxy_set_header Connection "upgrade"; proxy_set_header Upgrade $http_upgrade; proxy_read_timeout 300s;"#
            }
            _ => "",
        };
        let headers = if site.route.as_deref() == Some("socket") {
            ""
        } else {
            r#"proxy_set_header Connection ""; proxy_set_header Upgrade "";"#
        };
        format!(
            r#"location / {{
        {proxy}
        proxy_http_version 1.1;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $remote_addr;
        proxy_set_header X-Forwarded-Proto $scheme;
        {headers}
        {extra}
        proxy_connect_timeout 5s;
    }}"#
        )
    } else if let Some(root) = &site.root {
        let fallback = match site.route.as_deref() {
            Some("spa") => "/index.html",
            Some("html") => "$uri.html =404",
            _ => "=404",
        };
        format!(
            r#"root {root};
    index index.html;
    error_page 404 /404.html;
    location = /404.html {{ try_files $uri =404; }}
    autoindex off;
    disable_symlinks on;
    location ~ /[.] {{ return 404; }}
    location ~* [.]((php[0-9]?|phtml|cgi|py|sh|sql|bak|key|pem)(/|$)) {{ return 404; }}
    location = /index.html {{ try_files $uri =404; }}
    location / {{ try_files $uri $uri/ {fallback}; }}"#
        )
    } else if site.bundle {
        let fallback = match site.route.as_deref() {
            Some("spa") => "/index.html",
            Some("html") => "$uri.html =404",
            _ => "=404",
        };
        format!(
            "root {}; index index.html; location / {{ try_files $uri $uri/ {fallback}; }}",
            content(site)
        )
    } else {
        format!(
            r#"location = / {{ rewrite ^ /index.html last; }}
    location = /index.html {{ alias {}; default_type text/html; charset utf-8; }}
    location / {{ {} }}"#,
            content(site),
            if site.route.as_deref() == Some("spa") {
                "rewrite ^ /index.html last;"
            } else {
                "return 404;"
            }
        )
    }
}

// Read only a bounded tail from the current managed site's own log.
fn recent_lines(mut input: impl Read + io::Seek) -> io::Result<String> {
    use io::SeekFrom;
    let end = input.seek(SeekFrom::End(0))?;
    let start = end.saturating_sub(32 * 1024);
    input.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    input.take(end - start).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let tail = if start == 0 {
        &*text
    } else {
        text.split_once('\n').map_or("", |v| v.1)
    };
    let mut lines = tail.lines().rev().take(100).collect::<Vec<_>>();
    lines.reverse();
    Ok(lines.join("\n"))
}

fn site_log(site: &Site, errors: bool) -> Result<Value> {
    use rustix::fs::OFlags;
    use std::os::unix::fs::OpenOptionsExt;
    let kind = if errors { "error" } else { "access" };
    let filename = format!("/var/log/nginx/armguard-{}.{kind}.log", site.domain);
    let directive = format!("{kind}_log {filename}");
    let conf = fs::read_to_string(path(&site.domain)).map_err(failure)?;
    if !conf
        .lines()
        .any(|line| line.trim_start().starts_with(&directive))
    {
        return Ok(json!({"configured":false,"body":""}));
    }
    let body = match fs::OpenOptions::new()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(filename)
    {
        Ok(f) if f.metadata().is_ok_and(|m| m.is_file()) => recent_lines(f).map_err(failure)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        _ => return Err((500, "无法读取本站日志，请检查 Nginx 日志目录")),
    };
    Ok(json!({"configured":true,"body":body}))
}

fn render(site: &Site) -> Result<String> {
    let name = &site.domain;
    if let Some(root) = &site.root {
        site_root::validate(root)?;
    }
    if !protocol::aliases_valid(name, &site.aliases) {
        return Err(BAD);
    }
    let hosts = std::iter::once(name.as_str())
        .chain(site.aliases.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ");
    let meta = serde_json::to_string(site).map_err(|_| IO)?;
    let proxy = if site.enabled {
        site.target()?.map(|t| t.directives()).transpose()?
    } else {
        None
    };
    let extra = site
        .rules
        .as_ref()
        .map(site_rules::render)
        .transpose()?
        .unwrap_or_default();
    let route = if site.enabled {
        format!("{extra}{}", body(site, proxy.as_deref()))
    } else {
        body(site, None)
    };
    let plain = if site.tls && site.enabled && site.force_https {
        let host = if site.aliases.is_empty() { name.as_str() } else { "$host" };
        format!("location / {{ add_header X-Content-Type-Options nosniff always; add_header Cache-Control no-store always; return 308 https://{host}$request_uri; }}")
    } else {
        route.clone()
    };
    let mut conf = format!(
        r#"{PREFIX}{meta}
server {{
    listen 80;
    listen [::]:80;
    server_name {hosts};
    access_log /var/log/nginx/armguard-{name}.access.log;
    error_log /var/log/nginx/armguard-{name}.error.log warn;
    add_header X-Content-Type-Options nosniff always;
    location ^~ /.well-known/acme-challenge/ {{ root {ACME}; }}
    {plain}
}}
"#
    );
    if site.tls {
        conf.push_str(&format!(
            r#"server {{
    listen 443 ssl;
    listen [::]:443 ssl;
    server_name {hosts};
    access_log /var/log/nginx/armguard-{name}.access.log;
    error_log /var/log/nginx/armguard-{name}.error.log warn;
    ssl_certificate /etc/letsencrypt/live/{name}/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/{name}/privkey.pem;
    ssl_protocols TLSv1.2 TLSv1.3;
    add_header X-Content-Type-Options nosniff always;
    {route}
}}
"#
        ));
    }
    Ok(conf)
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

fn file(path: &str, bytes: &[u8], mode: u32) -> Result<()> {
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(failure)?;
    f.write_all(bytes).map_err(failure)?;
    f.set_permissions(fs::Permissions::from_mode(mode))
        .map_err(failure)?;
    f.sync_all().map_err(failure)
}

fn replace(target: &str, data: Option<&[u8]>) -> Result<()> {
    if let Some(bytes) = data {
        let stage = format!("{DIR}/.stage-{}", revision()?);
        file(&stage, bytes, 0o600)?;
        fs::rename(stage, target).map_err(failure)?;
    } else {
        fs::remove_file(target).map_err(failure)?;
    }
    fs::File::open(DIR)
        .and_then(|d| d.sync_all())
        .map_err(failure)
}
fn reload() -> bool {
    run("/usr/bin/systemctl", &["reload", "nginx"])
}
fn apply(
    old: Option<&Site>,
    new: Option<&Site>,
    html: Option<&str>,
    assets: Option<&static_site::Assets>,
    adopt: bool,
    welcome: bool,
    archive: Option<fs::File>,
) -> Result<Value> {
    let domain = &old.or(new).ok_or(BAD)?.domain;
    let target = path(domain);
    let previous = if old.is_some() {
        Some(fs::read(&target).map_err(failure)?)
    } else {
        None
    };
    let conf = new
        .map(|site| plugins::website(site, render(site)?))
        .transpose()?;
    if let Some(site) = new.filter(|s| s.revision_content()) {
        if site.bundle {
            let assets = assets.ok_or(BAD)?;
            let dir = content(site);
            fs::create_dir(&dir).map_err(failure)?;
            if static_site::publish(Path::new(&dir), assets).is_err() {
                discard(site);
                return Err(BAD);
            }
        } else {
            file(&content(site), html.ok_or(BAD)?.as_bytes(), 0o644)?;
        }
    }
    let failed = (|| {
        replace(&target, conf.as_deref().map(str::as_bytes))?;
        let conflict = (409, "Nginx 配置冲突或重载失败，已恢复先前配置");
        if !validated() {
            return Err(conflict);
        }
        let ports = match new {
            Some(site) if site.enabled && !old.is_some_and(|s| s.enabled) => {
                admin::firewall::website_ports(site.tls)?
            }
            _ => None,
        };
        if let Some(site) = new {
            if let Some(root) = site.root.as_deref() {
                if old.and_then(|s| s.root.as_deref()) != Some(root) {
                    if adopt {
                        site_root::existing(root)?
                    } else {
                        site_root::create(root, &site.domain, assets, welcome, archive)?
                    }
                } else if site.enabled {
                    site_root::existing(root)?;
                }
            }
        }
        if !reload() {
            return Err(conflict);
        }
        if let Some(change) = ports {
            change.apply()?;
        }
        Ok(())
    })();
    if let Err(err) = failed {
        if previous.is_some() || Path::new(&target).exists() {
            replace(&target, previous.as_deref())?;
        }
        if !validated() || !reload() {
            return Err((500, "配置恢复后重载失败，请检查 Nginx"));
        }
        if let Some(site) = new.filter(|s| s.revision_content()) {
            discard(site);
        }
        return Err(err);
    }
    if let Some(site) = old.filter(|s| s.revision_content()) {
        // nginx reload returns before the previous workers stop accepting connections.
        std::thread::sleep(std::time::Duration::from_millis(500));
        discard(site);
    }
    Ok(json!(new))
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
fn certificate(domain: &str) -> Value {
    let file = format!("/etc/letsencrypt/live/{domain}/cert.pem");
    let Some(info) = text(
        "/usr/bin/openssl",
        &[
            "x509", "-in", &file, "-noout", "-issuer", "-enddate", "-serial",
        ],
    ) else {
        return Value::Null;
    };
    let field = |key: &str| {
        info.lines()
            .find_map(|line| line.strip_prefix(key))
            .unwrap_or("")
    };
    let expires = text("/usr/bin/date", &["-u", "-d", field("notAfter="), "+%s"])
        .and_then(|s| s.parse::<i64>().ok());
    json!({"xray":plugins::affected(domain),"issuer":field("issuer="),"expires":expires,"serial":field("serial="),
        "renewal":Path::new(&format!("/etc/letsencrypt/renewal/{domain}.conf")).is_file()})
}
fn inventory(policy: &Policy) -> Result<Value> {
    let domains = policy.protected_domains(panel_access::reserved()?)?;
    let panels: Vec<_> = domains
        .iter()
        .map(|domain| json!({"domain":domain,"certificate":certificate(domain)}))
        .collect();
    let mut list = vec![];
    for entry in fs::read_dir(DIR).map_err(failure)? {
        let name = entry.map_err(failure)?.file_name();
        if let Some(domain) = name
            .to_str()
            .and_then(|s| s.strip_suffix(".conf"))
            .filter(|s| domain_valid(s))
        {
            let mut site = json!(load(domain)?);
            site["certificate"] = certificate(domain);
            list.push(site);
        }
    }
    list.sort_by(|a, b| a["domain"].as_str().cmp(&b["domain"].as_str()));
    Ok(
        json!({"list":list,"panels":panels,
        "panel":domains.first().map_or("", String::as_str),
        "certificate":panels.first().map(|p| &p["certificate"]),
        "ports":policy.ports,"timer":run("/usr/bin/systemctl",&["is-active","--quiet","certbot.timer"]),
        "nginx":admin::ready("web")}),
    )
}
fn certbot_args<'a>(
    action: &str,
    domain: &'a str,
    aliases: &'a [String],
    agree_tos: bool,
) -> Result<Vec<&'a str>> {
    let mut args = vec!["--non-interactive", "--cert-name", domain];
    match action {
        "issue" => args.extend([
            "certonly",
            "--webroot",
            "-w",
            ACME,
            "-d",
            domain,
            "--keep-until-expiring",
        ]),
        "test" | "renew" => {
            args.extend(["renew", "--no-random-sleep-on-renew"]);
            if action == "test" {
                args.extend(["--dry-run", "--run-deploy-hooks"]);
            }
        }
        _ => return Err(BAD),
    }
    if action == "issue" {
        // Older clients can still issue with an existing account.
        if agree_tos {
            args.extend(["--agree-tos", "--register-unsafely-without-email"]);
        }
        for alias in aliases {
            args.extend(["-d", alias.as_str()]);
        }
    }
    Ok(args)
}

fn certbot(action: &str, domain: &str, aliases: &[String], agree_tos: bool) -> Result<()> {
    let output = Command::new("/usr/bin/certbot")
        .args(certbot_args(action, domain, aliases, agree_tos)?)
        .output()
        .map_err(|_| (502, "无法启动 Certbot，请检查软件安装状态"))?;
    if !output.status.success() {
        // Keep raw ACME responses out of the task history.
        let reason = [&output.stdout, &output.stderr]
            .into_iter()
            .find_map(|bytes| certbot_reason(&String::from_utf8_lossy(bytes)))
            .unwrap_or("Certbot 未完成，请检查 /var/log/letsencrypt/letsencrypt.log");
        return Err((502, reason));
    }
    Ok(())
}

fn certbot_reason(text: &str) -> Option<&'static str> {
    if text.contains("Timeout during connect") || text.contains("Connection refused") {
        Some("验证服务器无法连接网站，请核对域名解析，并在云防火墙和系统防火墙放行公网 TCP 80")
    } else if text.contains("DNS problem") || text.contains("no valid A records") {
        Some("域名解析失败，请核对主域名和所有别名的 A、AAAA 记录")
    } else if text.contains("Invalid response from") {
        Some("验证文件响应异常，请检查域名解析、CDN 和 /.well-known/acme-challenge/ 路径")
    } else if text.contains("--agree-tos") || text.contains("--register-unsafely-without-email") {
        Some("尚未完成 Certbot 账户注册，请刷新面板重新申请并确认服务条款，或先在服务器上注册账户")
    } else {
        None
    }
}

fn unique(site: &Site, panels: &[String]) -> Result<()> {
    let hosts = std::iter::once(&site.domain)
        .chain(&site.aliases)
        .collect::<Vec<_>>();
    let conflict = (409, "域名冲突");
    for name in &hosts {
        if panels.contains(name) {
            return Err((403, "面板域名受保护"));
        }
        if **name != site.domain && issued(name) {
            return Err(conflict);
        }
        if let Some(target) = site.target()? {
            target.check_site(name, panels)?
        }
    }
    for ent in fs::read_dir(DIR).map_err(failure)? {
        let key = ent.map_err(failure)?.file_name();
        let Some(domain) = key
            .to_str()
            .and_then(|s| s.strip_suffix(".conf"))
            .filter(|d| domain_valid(d))
        else {
            continue;
        };
        if domain == site.domain {
            continue;
        }
        let other = load(domain)?;
        if std::iter::once(&other.domain)
            .chain(&other.aliases)
            .any(|s| hosts.contains(&s))
        {
            return Err(conflict);
        }
        if let (Some(a), Some(b)) = (&site.root, &other.root) {
            if Path::new(a).starts_with(b) || Path::new(b).starts_with(a) {
                return Err((409, "同一目录或嵌套目录已绑定"));
            }
        }
    }
    Ok(())
}
fn execute(req: Request, archive: &mut Option<fs::File>) -> Result<Value> {
    if !req.valid() {
        return Err(BAD);
    }
    if req.action == "create" && !admin::ready("web") {
        return Err((503, "请先在应用商店安装并启动 Nginx"));
    }
    let policy: Policy =
        serde_json::from_slice(&fs::read(POLICY).map_err(failure)?).map_err(|_| IO)?;
    if req.action == "list" {
        return inventory(&policy);
    }
    let domain = &req.domain;
    let lock = fs::File::open(POLICY).map_err(failure)?;
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| (409, "另一个网站或证书操作正在进行"))?;
    let panels = policy.protected_domains(panel_access::reserved()?)?;
    if panels.contains(domain) {
        if !matches!(req.action.as_str(), "test" | "renew") {
            return Err((403, "面板域名受保护"));
        }
        certbot(&req.action, domain, &[], false)?;
        return Ok(certificate(domain));
    }
    let old = if req.action == "create" {
        if Path::new(&path(domain)).exists() || issued(domain) {
            return Err((409, "域名或证书已存在"));
        }
        None
    } else {
        Some(load(domain)?)
    };
    let previous = old.as_ref();
    if matches!(req.action.as_str(), "access_log" | "error_log") {
        return site_log(previous.ok_or(MISSING)?, req.action == "error_log");
    }
    if matches!(req.action.as_str(), "read" | "snapshot") {
        let site = previous.ok_or(MISSING)?;
        let assets = if req.action == "snapshot" {
            if let Some(root) = &site.root {
                site_root::existing(root)?;
                let mut tmp = scratch()?;
                admin::system_files::tree::pack_site(root, &mut tmp)
                    .map_err(|(code, _)| (code, "站点备份失败"))?;
                io::Seek::rewind(&mut tmp).map_err(failure)?;
                *archive = Some(tmp);
                None
            } else if site.bundle {
                Some(static_site::read(Path::new(&content(site))).map_err(|_| IO)?)
            } else {
                None
            }
        } else {
            None
        };
        return Ok(
            json!({"revision":site.revision,"route":site.route,"rules":site.rules,"port":site.port,"upstream":site.upstream,
            "root":site.root,"aliases":site.aliases,"zip_size":archive.as_ref().and_then(|f|f.metadata().ok()).map(|m|m.len()),"remark":site.remark,"bundle":site.bundle,"assets":assets,
            "html":if !site.bundle && site.revision_content(){fs::read_to_string(content(site)).map_err(failure)?}else{String::new()}}),
        );
    }
    if previous.map(|s| &s.revision) != req.revision.as_ref() {
        return Err(CONFLICT);
    }
    if req.action == "remove" {
        if issued(domain) || previous.is_some_and(|s| s.tls) {
            return Err((409, "已绑定证书，请使用停用以保留续期验证"));
        }
        return apply(previous, None, None, None, false, false, None);
    }
    let mut next = old.clone().unwrap_or(Site {
        domain: domain.clone(),
        aliases: vec![],
        port: None,
        upstream: None,
        enabled: req.enabled.unwrap_or(true),
        route: None,
        rules: None,
        bundle: false,
        root: None,
        remark: None,
        tls: false,
        force_https: default_force_https(),
        revision: String::new(),
    });
    let mut html = None;
    let mut assets = req.assets;
    if req.directory.is_some()
        || (assets.is_some()
            && (req.html.is_some()
                || req.port.is_some()
                || !matches!(req.action.as_str(), "create" | "update")))
    {
        return Err(BAD);
    }
    match req.action.as_str() {
        "create" | "update" => {
            if let Some(aliases) = req.aliases {
                if next.tls && aliases != next.aliases {
                    return Err((409, "已绑定证书"));
                }
                next.aliases = aliases;
            }
            next.port = req.port;
            next.upstream = req.upstream;
            if let Some(remark) = req.remark {
                next.remark = (!remark.trim().is_empty()).then(|| remark.trim().to_owned());
            }
            next.root = req.root;
            if !next.is_proxy() && req.html.is_none() && assets.is_none() && next.root.is_none() {
                next.root = Some(match previous {
                    Some(site) => site.root.clone().ok_or(BAD)?,
                    None => format!("/www/wwwroot/{domain}"),
                });
            }
            if let Some(root) = next.root.as_deref() {
                site_root::validate(root)?;
                if assets.is_some() && req.action != "create" {
                    return Err(BAD);
                }
            } else if let Some(target) = next.target()? {
                if req.html.is_some() || assets.is_some() {
                    return Err(BAD);
                }
                target.check_site(domain, &panels)?;
                if next.upstream.is_some() {
                    next.upstream = Some(target.url());
                }
            } else if assets.is_none() {
                let input = req
                    .html
                    .filter(|s| !s.trim().is_empty() && s.len() <= 49152 && !s.contains('\0'))
                    .ok_or(BAD)?;
                html = Some(input);
            }
            next.bundle = next.root.is_none() && assets.is_some();
            next.route = req.route;
            if req.rules.is_some() {
                next.rules = req.rules
            }
            unique(&next, &panels)?;
        }
        "rules" => {
            next.rules = Some(req.rules.ok_or(BAD)?);
            next.route = req.route;
        }
        "toggle" => next.enabled = req.enabled.ok_or(BAD)?,
        "force_https" => {
            if !next.tls {
                return Err((409, "请先启用网站 HTTPS"));
            }
            next.force_https = req.enabled.ok_or(BAD)?;
        }
        "issue" => {
            if next.tls || !next.enabled {
                return Err((409, "请确认网站已启用且尚未绑定证书"));
            }
            if let Some(change) = admin::firewall::website_ports(true)? {
                change.apply()?;
            }
            certbot("issue", domain, &next.aliases, req.agree_tos == Some(true))?;
            next.tls = true;
        }
        "test" | "renew" => {
            if !next.tls {
                return Err((409, "请先申请证书"));
            }
            certbot(&req.action, domain, &[], false)?;
            return Ok(certificate(domain));
        }
        _ => return Err(BAD),
    }
    if !matches!(
        (next.is_proxy(), next.route.as_deref()),
        (_, None | Some("plain")) | (false, Some("spa")) | (true, Some("socket" | "php"))
    ) && !(next.route.as_deref() == Some("html") && (next.root.is_some() || next.bundle))
    {
        return Err(BAD);
    }
    if next.bundle && assets.is_none() {
        assets = Some(static_site::read(Path::new(&content(&next))).map_err(|_| IO)?);
    }
    if next.enabled {
        if let Some(target) = next.target()? {
            target.check_site(domain, &panels)?;
        }
    }
    if next.revision_content() && !next.bundle && html.is_none() {
        html = Some(fs::read_to_string(content(&next)).map_err(failure)?);
    }
    next.revision = revision()?;
    apply(
        previous,
        Some(&next),
        html.as_deref(),
        assets.as_ref(),
        req.adopt,
        req.welcome.unwrap_or(true),
        archive.take(),
    )
}

fn manage(request: protocol::ServiceRequest) -> Result<Value> {
    if !request.allowed() {
        return Err(BAD);
    }
    if request.operation != "list" {
        // Serialize with website edits when configured. Core service control
        // must work on a minimal host without nginx or a website policy.
        let lock = match fs::File::open(POLICY) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::File::open("/opt/armguard-v1").map_err(failure)?
            }
            Err(e) => return Err(failure(e)),
        };
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .map_err(|_| CONFLICT)?;
        if request.unit == "nginx.service" && !validated() {
            return Err(CONFLICT);
        }
        let good = if request.operation == "reload" {
            reload()
        } else {
            run(
                "/usr/bin/timeout",
                &[
                    "18",
                    "/usr/bin/systemctl",
                    "--no-ask-password",
                    &request.operation,
                    &request.unit,
                ],
            )
        };
        if !good {
            return Err(CONFLICT);
        }
    }
    let mut list = vec![];
    for unit in [
        "nginx.service",
        "docker.service",
        "ssh.service",
        "armguard-v1.service",
        "certbot.timer",
        "armguard-inventory.timer",
        "armguard-inventory.service",
    ] {
        let info=text("/usr/bin/systemctl",&["show","--property=LoadState,ActiveState,SubState,UnitFileState,MainPID,MemoryCurrent,Result",unit]).unwrap_or_default();
        let property = |name: &str| {
            info.lines()
                .find_map(|line| {
                    line.split_once('=')
                        .filter(|(k, _)| *k == name)
                        .map(|(_, v)| v)
                })
                .unwrap_or("")
        };
        let controls = ["start", "restart", "stop", "reload"]
            .into_iter()
            .filter(|action| {
                property("LoadState") == "loaded"
                    && protocol::ServiceRequest {
                        unit: unit.into(),
                        operation: action.to_string(),
                    }
                    .allowed()
            })
            .collect::<Vec<_>>();
        list.push(json!({"unit":unit,"active":property("ActiveState"),"load":property("LoadState"),"state":property("SubState"),
            "startup":property("UnitFileState"),"pid":property("MainPID").parse::<u32>().ok(),"memory":property("MemoryCurrent").parse::<u64>().ok(),"result":property("Result"),"controls":controls}));
    }
    Ok(json!({"list":list}))
}

// Private, unlinked scratch file. ZIP needs seek, the socket stays sequential.
fn scratch() -> Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let path = format!("{WWW}/.ag-{}", revision()?);
    let f = fs::OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .map_err(failure)?;
    fs::remove_file(path).map_err(failure)?;
    Ok(f)
}
fn handle(archive: &mut Option<fs::File>) -> Result<Value> {
    let admin_only = std::env::args().nth(1).as_deref() == Some("--system");
    if !admin_only {
        use io::BufRead;
        let mut input = io::stdin().lock();
        if input.fill_buf().map_err(failure)?.first() == Some(&0) {
            input.consume(1);
            let mut line = vec![];
            input
                .by_ref()
                .take(16384)
                .read_until(b'\n', &mut line)
                .map_err(failure)?;
            if line.last() != Some(&b'\n') {
                return Err(BAD);
            }
            let req: Request = serde_json::from_slice(&line).map_err(|_| BAD)?;
            if req.action != "create"
                || req.enabled != Some(false)
                || req.adopt
                || req.root.as_deref() != Some(&format!("/www/wwwroot/{}", req.domain))
                || req.assets.is_some()
            {
                return Err(BAD);
            }
            let mut tmp = scratch()?;
            let max = admin::system_files::tree::ZIP_LIMIT;
            if io::copy(&mut input.take(max + 1), &mut tmp).map_err(failure)? > max {
                return Err(BAD);
            }
            io::Seek::rewind(&mut tmp).map_err(failure)?;
            return execute(req, &mut Some(tmp));
        }
    }
    let limit = if admin_only {
        6 * 1024 * 1024 + 32768
    } else {
        8 * 1024 * 1024
    };
    let mut data = Vec::new();
    io::stdin()
        .take(limit)
        .read_to_end(&mut data)
        .map_err(failure)?;
    if data.len() >= limit as usize {
        return Err(BAD);
    }
    if let Ok(service) = serde_json::from_slice::<protocol::ServiceRequest>(&data) {
        return manage(service);
    }
    if admin_only {
        return admin::handle(serde_json::from_slice(&data).map_err(|_| BAD)?);
    }
    execute(serde_json::from_slice(&data).map_err(|_| BAD)?, archive)
}
fn main() {
    if std::env::args().nth(1).as_deref() == Some("--xray-check") {
        match plugins::diagnostic() {
            Ok(info) => println!("{info}"),
            Err((_, reason)) => {
                eprintln!("{reason}");
                std::process::exit(1);
            }
        }
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--xray-renew") {
        if plugins::renew().is_err() {
            eprintln!("Xray certificate deployment failed, check ArmGuard.");
            std::process::exit(1);
        }
        return;
    }
    use std::io::BufRead;
    // Existing JSON-only clients (including website services) keep the old protocol.
    if std::env::args().nth(1).as_deref() == Some("--system") {
        let mut input = io::stdin().lock();
        if input.fill_buf().ok().and_then(|b| b.first()) == Some(&0) {
            input.consume(1);
            let result = admin::system_files::transfer(input);
            let (reply, payload) = match result {
                Ok((data, raw)) => (
                    Reply {
                        code: 0,
                        message: "ok".into(),
                        data,
                    },
                    raw,
                ),
                Err((code, message)) => (
                    Reply {
                        code,
                        message: message.into(),
                        data: Value::Null,
                    },
                    Vec::new(),
                ),
            };
            let mut output = io::stdout().lock();
            if serde_json::to_writer(&mut output, &reply).is_ok() && output.write_all(b"\n").is_ok()
            {
                let _ = output.write_all(&payload);
            }
            return;
        }
    }
    let mut archive = None;
    let reply = match handle(&mut archive) {
        Ok(data) => Reply {
            code: 0,
            message: "ok".into(),
            data,
        },
        Err((code, message)) => Reply {
            code,
            message: message.into(),
            data: Value::Null,
        },
    };
    let mut out = io::stdout().lock();
    if serde_json::to_writer(&mut out, &reply).is_ok() && reply.code == 0 {
        if let Some(mut file) = archive {
            if out.write_all(b"\n").is_ok() {
                let _ = io::copy(&mut file, &mut out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn optional_panel_and_additional_entry_are_reserved_once() {
        let mut policy: Policy = serde_json::from_str(r#"{"panel":""}"#).unwrap();
        assert!(policy.protected_domains(None).unwrap().is_empty());
        let entry = Some("login.example.org".to_owned());
        assert_eq!(policy.protected_domains(entry.clone()).unwrap(), ["login.example.org"]);
        policy.panel = "login.example.org".into();
        assert_eq!(policy.protected_domains(entry.clone()).unwrap(), ["login.example.org"]);
        policy.panel = "panel.example.org".into();
        let panels = policy.protected_domains(entry).unwrap();
        assert_eq!(panels, ["panel.example.org", "login.example.org"]);
        assert_eq!(policy.protected_domains(None).unwrap(), ["panel.example.org"]);
        policy.panel = "invalid".into();
        assert!(policy.protected_domains(None).is_err());
    }
    #[test]
    fn log_tail_is_bounded_and_skips_partial_lines() {
        let input =
            "x".repeat(40000) + "\n" + &(0..120).map(|i| format!("{i}\n")).collect::<String>();
        let result = recent_lines(io::Cursor::new(input)).unwrap();
        assert_eq!(result.lines().count(), 100);
        assert!(result.starts_with("20\n") && result.ends_with("119"));
    }
    #[test]
    fn registration_only_on_confirmed_issuance() {
        let aliases = ["www.example.org".to_owned()];
        for (action, consent) in [("issue", false), ("issue", true), ("test", true), ("renew", true)] {
            let args = certbot_args(action, "example.org", &aliases, consent).unwrap();
            for flag in ["--agree-tos", "--register-unsafely-without-email"] {
                assert_eq!(args.contains(&flag), action == "issue" && consent);
            }
            assert_eq!(args.contains(&"www.example.org"), action == "issue");
            assert_eq!(args.contains(&"--dry-run"), action == "test");
        }
    }
    #[test]
    fn certbot_connection_failure_identifies_firewalls() {
        let reason = certbot_reason("Detail: Timeout during connect (likely firewall problem)").unwrap();
        assert!(reason.contains("云防火墙") && reason.contains("TCP 80"));
        assert!(certbot_reason("other error").is_none());
    }
    #[test]
    fn host_and_challenge_survive_toggles() {
        let mut site = Site {
            domain: "web.example.org".into(),
            aliases: vec![],
            port: Some(8080),
            upstream: None,
            enabled: true,
            route: None,
            rules: None,
            bundle: false,
            root: None,
            remark: None,
            tls: true,
            force_https: true,
            revision: "id".into(),
        };
        let target = site.target().unwrap().unwrap();
        assert_eq!(target.url(), "http://127.0.0.1:8080");
        site.port = None;
        site.upstream = Some("http://192.0.2.4:8099/app".into());
        let text = render(&site).unwrap();
        assert!(text.contains("access_log /var/log/nginx/armguard-web.example.org.access.log;"));
        assert!(text.contains("proxy_pass http://192.0.2.4:8099/app/;"));
        assert!(text.contains("return 308 https://web.example.org$request_uri"));
        site.upstream = None;
        site.root = Some("/www/wwwroot/web.example.org".into());
        let text = render(&site).unwrap();
        assert!(text.contains("access_log /var/log/nginx/armguard-web.example.org.access.log;"));
        assert!(text.contains("root /www/wwwroot/web.example.org;"));
        assert!(text.contains("index index.html;"));
        assert!(text.contains("disable_symlinks on;"));
        site.aliases = vec!["www.web.example.org".into()];
        let multi = render(&site).unwrap();
        assert_eq!(
            multi
                .matches("server_name web.example.org www.web.example.org;")
                .count(),
            2
        );
        assert!(multi.contains("return 308 https://$host$request_uri"));
        assert!(multi.contains("Cache-Control no-store"));
        let mut legacy = json!(site);
        legacy.as_object_mut().unwrap().remove("force_https");
        assert!(serde_json::from_value::<Site>(legacy).unwrap().force_https);
        site.force_https = false;
        let dual = render(&site).unwrap();
        assert!(!dual.contains("return 308"));
        assert_eq!(dual.matches("root /www/wwwroot/web.example.org;").count(), 2);
        assert!(dual.contains("listen 443 ssl;"));
        for config in [&dual, &multi] {
            assert!(config.contains("location ^~ /.well-known/acme-challenge/"));
        }
        site.force_https = true;
        site.aliases.push(site.domain.clone());
        assert!(render(&site).is_err());
        site.aliases.clear();
        assert!(!site.revision_content());
        site.enabled = false;
        let text = render(&site).unwrap();
        assert!(text.contains("access_log /var/log/nginx/armguard-web.example.org.access.log;"));
        assert!(!text.contains("root /www/wwwroot/"));
        assert!(text.contains("location / { return 404; }"));
        assert!(!text.contains("proxy_pass"));
        assert!(text.contains("acme-challenge"));
    }
}

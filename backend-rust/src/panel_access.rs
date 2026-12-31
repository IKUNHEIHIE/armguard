//! Optional additional HTTPS listener. Never replace the installer or operator's existing host.
use super::{
    admin, domain_valid, failure, fs, io, json, load, protocol::Admin, run, text, Policy, Result,
    Value, BAD, DIR, IO, POLICY,
};
use serde::{Deserialize, Serialize};
use std::{net::TcpListener, path::Path};

const CONFIG: &str = "/etc/nginx/armguard/panel-entry.conf";
const PREFIX: &str = "# armguard-entry ";
const TEMPLATE: &str = include_str!("../deploy/panel.nginx.conf");
#[derive(Serialize, Deserialize)]
struct Entry {
    domain: String,
    port: u16,
    revision: String,
}

fn read() -> Result<(Option<Entry>, Option<String>)> {
    match fs::read_to_string(CONFIG) {
        Ok(data) => {
            let header = data
                .lines()
                .next()
                .and_then(|s| s.strip_prefix(PREFIX))
                .ok_or((409, "入口文件不属于 MintPanel，未更改"))?;
            let entry: Entry = serde_json::from_str(header).map_err(|_| IO)?;
            if !domain_valid(&entry.domain) || entry.port < 1024 {
                return Err(IO);
            }
            Ok((Some(entry), Some(data)))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((None, None)),
        Err(e) => Err(failure(e)),
    }
}
pub(super) fn reserved() -> Result<Option<String>> {
    Ok(read()?.0.map(|e| e.domain))
}
fn render(entry: &Entry, port: u16, terminal: u16) -> Result<String> {
    let host = &entry.domain;
    if !domain_valid(host) || entry.port < 1024 {
        return Err(BAD);
    }
    let public = entry.port;
    let (_, tls) = TEMPLATE.split_once("    listen 443 ssl;").ok_or(IO)?;
    let block = tls
        .replace(
            "listen [::]:443 ssl;",
            &format!("listen [::]:{public} ssl;"),
        )
        .replace("https://PANEL_HOST", &format!("https://{host}:{public}"))
        .replace("127.0.0.1:18089", "127.0.0.1:HTTP_PORT")
        .replace("127.0.0.1:18091", &format!("127.0.0.1:{terminal}"))
        .replace("HTTP_PORT", &port.to_string())
        .replace("armguard_login", "ag_entry_login")
        .replace("PANEL_HOST", host);
    let meta = serde_json::to_string(entry).map_err(|_| IO)?;
    Ok(format!("{PREFIX}{meta}\nlimit_req_zone $binary_remote_addr zone=ag_entry_login:1m rate=10r/m;\nserver {{\n    listen {public} ssl;{block}"))
}

fn available(domain: &str) -> Result<()> {
    for file in fs::read_dir(DIR).map_err(failure)? {
        let name = file.map_err(failure)?.file_name();
        if let Some(other) = name
            .to_str()
            .and_then(|s| s.strip_suffix(".conf"))
            .filter(|s| domain_valid(s))
        {
            if other == domain || load(other)?.aliases.iter().any(|s| s == domain) {
                return Err((409, "该域名已经绑定网站，请使用面板专用域名"));
            }
        }
    }
    let cert = format!("/etc/letsencrypt/live/{domain}/fullchain.pem");
    if !Path::new(&cert).is_file()
        || !run(
            "/usr/bin/openssl",
            &["x509", "-in", &cert, "-noout", "-checkend", "0"],
        )
    {
        return Err((400, "需要该域名有效的本机 HTTPS 证书"));
    }
    Ok(())
}
fn probe(e: &Entry) -> bool {
    let addr = format!("{}:{}:127.0.0.1", e.domain, e.port);
    let url = format!("https://{}:{}/healthz", e.domain, e.port);
    (0..6).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(250));
        text(
            "/usr/bin/curl",
            &[
                "-q",
                "--noproxy",
                "*",
                "--resolve",
                &addr,
                "--max-time",
                "2",
                "-s",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                &url,
            ],
        )
        .as_deref()
            == Some("200")
    })
}
pub(super) fn handle(req: Admin) -> Result<Value> {
    let ports = text(
        "/usr/bin/systemctl",
        &[
            "show",
            "armguard-v1.service",
            "--property=Environment",
            "--value",
        ],
    )
    .unwrap_or_default();
    let number = |key: &str| {
        ports
            .split_whitespace()
            .find_map(|s| s.strip_prefix(key)?.parse::<u16>().ok())
    };
    let port = number("ARMGUARD_PORT=");
    let terminal = number("ARMGUARD_TERMINAL_PORT=");
    let policy = fs::read(POLICY)
        .ok()
        .and_then(|data| serde_json::from_slice::<Policy>(&data).ok());
    if req.scope == "read" {
        return Ok(
            json!({"entry":read()?.0,"port":port,"terminal":terminal,"panel":policy.map(|v|v.panel),"nginx":admin::ready("web"),"version":env!("CARGO_PKG_VERSION")}),
        );
    }
    if policy.is_none() || !admin::ready("web") {
        return Err((409, "请先在应用商店启用 Nginx"));
    }
    let lock = fs::File::open(POLICY).map_err(failure)?;
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| (409, "网站配置正在更新"))?;
    let (old, previous) = read()?;
    if old.as_ref().map(|e| &e.revision) != req.revision.as_ref() {
        return Err((409, "入口已变化，请刷新"));
    }
    let next = match req.scope.as_str() {
        "save" => {
            let public = req
                .target
                .parse::<u16>()
                .ok()
                .filter(|p| *p >= 1024)
                .ok_or((400, "请填写 1024 至 65535 的端口"))?;
            if !domain_valid(&req.name) {
                return Err((400, "请填写有效的完整域名"));
            }
            if !old.as_ref().is_some_and(|e| e.port == public) {
                let used = (409, "端口已被占用，请更换端口");
                TcpListener::bind(("0.0.0.0", public)).map_err(|_| used)?;
                TcpListener::bind(("::", public)).map_err(|_| used)?;
            }
            available(&req.name)?;
            Some(Entry {
                domain: req.name,
                port: public,
                revision: super::revision()?,
            })
        }
        "remove" if old.is_some() => None,
        _ => return Err(BAD),
    };
    let config = next
        .as_ref()
        .map(|e| render(e, port.ok_or(IO)?, terminal.ok_or(IO)?))
        .transpose()?;
    super::replace(CONFIG, config.as_deref().map(str::as_bytes))?;
    let applied = if super::validated() && super::reload() && next.as_ref().is_none_or(probe) {
        next.as_ref().map_or(Ok(()), |e| {
            admin::firewall::ensure_port_allowed(e.port, "MintPanel 面板入口（自动放行）")
        })
    } else {
        Err((409, "入口验证未通过，已回退。请检查证书、端口和 Nginx 配置"))
    };
    if let Err(err) = applied {
        super::replace(CONFIG, previous.as_deref().map(str::as_bytes))?;
        if !super::validated() || !super::reload() {
            return Err((500, "已还原文件，请检查 Nginx 服务"));
        }
        return Err(err);
    }
    Ok(json!({"entry":next}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extra_listener_keeps_local_terminal_origin() {
        let e = Entry {
            domain: "panel.example.org".into(),
            port: 8443,
            revision: "v".into(),
        };
        let conf = render(&e, 18489, 18491).unwrap();
        assert!(
            conf.contains("listen 8443 ssl;") && conf.contains("https://panel.example.org:8443")
        );
        assert!(
            conf.contains("Origin http://127.0.0.1:18489;")
                && conf.contains("proxy_pass http://127.0.0.1:18491;")
        );
        assert!(
            !conf.contains("PANEL_HOST")
                && !conf.contains("listen 80;")
                && !conf.contains("armguard_login")
        );
    }
}

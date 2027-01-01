//! One Nginx stream listener per host. Only rewrite generated, matching files.
use super::*;
use std::collections::BTreeSet;

use crate::{
    checked_site, owners,
    shared_443::{current, Routes, COLLISION, DIRECT, DRIFT, LOCAL, SNIPPET},
};
const PORT: Failure = (
    409,
    "443 已被其他服务或未接管的实例占用，请先接管节点或改用独立端口",
);
pub(super) const MODULE: Failure = (
    409,
    "共享 443 需要运行中的 Nginx 和 Stream 模块，请在应用商店修复 Nginx 或选择独立端口",
);
const RELOAD: Failure = (
    502,
    "共享 443 未生效，已尝试恢复原配置，请检查 Nginx 和端口占用",
);

impl Routes {
    fn of(unit: &str, plan: &Plan) -> Result<Self> {
        let mut r = Self {
            unit: unit.into(),
            ..Self::default()
        };
        for n in nodes::all(plan).into_iter().filter(|n| !n.disabled) {
            let meta = &plan.meta["nodes"][n.id()];
            if meta["shared"] != true {
                continue;
            }
            let v = &n.v;
            let port = nodes::port(&v["port"]);
            if port < 1024
                || v["listen"] != "127.0.0.1"
                || v["streamSettings"]["sockopt"]["acceptProxyProtocol"] != true
            {
                return Err(DRIFT);
            }
            for name in names(v, meta)? {
                if r.names.insert(name, port).is_some() {
                    return Err(COLLISION);
                }
            }
        }
        Ok(r)
    }
}
pub(super) fn names(v: &Value, meta: &Value) -> Result<BTreeSet<String>> {
    let st = &v["streamSettings"];
    let invalid = (
        409,
        "仅支持有明确域名 SNI 的 VLESS + REALITY 或 VLESS / VMess + TLS 节点共享 443",
    );
    if !(v["protocol"] == "vless" || v["protocol"] == "vmess" && st["security"] == "tls")
        || !matches!(s(&st["network"]), "" | "tcp" | "raw")
    {
        return Err(invalid);
    }
    let raw = match s(&st["security"]) {
        "reality" => arr(&st["realitySettings"]["serverNames"])
            .iter()
            .map(s)
            .collect::<Vec<_>>(),
        "tls" => vec![[
            s(&meta["sni"]),
            s(&st["tlsSettings"]["serverName"]),
            s(&meta["host"]),
        ]
        .into_iter()
        .find(|n| !n.is_empty())
        .ok_or(invalid)?],
        _ => return Err(invalid),
    };
    let set: BTreeSet<_> = raw.iter().map(|n| n.to_ascii_lowercase()).collect();
    if set.is_empty() || set.len() > 64 || set.iter().any(|n| !domain_valid(n)) {
        return Err(invalid);
    }
    Ok(set)
}

pub(super) fn ready() -> bool {
    Path::new(crate::POLICY).is_file()
        && Path::new("/etc/nginx/sites-enabled/zz-armguard-sites").is_file()
        && Path::new("/etc/nginx/modules-enabled").is_dir()
        && Path::new("/usr/lib/nginx/modules/ngx_stream_module.so").is_file()
        && output("/usr/bin/systemctl", &["is-active", "nginx"]) == "active"
}

pub(super) fn prepare(domain: &str, rev: Option<&str>) -> Result<Value> {
    let site = checked_site(domain, rev)?;
    if let Some(routes) = current()? {
        routes.check(&site)?;
        if !owners()?.contains("\"nginx\"") {
            return Err(RELOAD);
        }
        return Ok(Value::Null);
    }
    let sockets = owners()?;
    if sockets.lines().all(|l| l.contains("\"nginx\"")) {
        return Ok(Value::Null);
    }
    if enabled() {
        for unit in service::units()?.into_iter().take(32) {
            if !Path::new(ROOT).join(&unit).join("managed").exists() {
                continue;
            }
            let pid = service::property(&unit, "MainPID");
            if pid.is_empty() || !sockets.lines().all(|l| l.contains(&format!("pid={pid},"))) {
                continue;
            }
            let i = Instance::load(&unit)?;
            let p = nodes::migrate(&i)?;
            Routes::of(&unit, &p)?.check(&site)?;
            // Avoid restarting a node when the firewall would reject issuance.
            // The website worker rechecks under lock before starting Certbot.
            crate::firewall::website_ports(true)?;
            i.commit(p, false)?;
            return Ok(Value::Null);
        }
    }
    Err(PORT)
}

// Files are changed under the website policy lock and remain reversible until
// both services have acknowledged the candidate. Never touch third-party vhosts.
struct Edit {
    path: PathBuf,
    old: Option<String>,
    new: Option<String>,
}
#[derive(Default)]
pub(super) struct Change {
    lock: Option<fs::File>,
    edits: Vec<Edit>,
    reloaded: bool,
}
fn write(path: &Path, data: &Option<String>) -> Result<()> {
    match data {
        Some(text) => save(path, text.as_bytes(), 0o600, 0),
        None if path.exists() => fs::remove_file(path).map_err(err),
        None => Ok(()),
    }
}
fn workers() -> Result<BTreeSet<String>> {
    let pid = fs::read_to_string("/run/nginx.pid").map_err(|_| RELOAD)?;
    let pid = pid.trim().parse::<u32>().map_err(|_| RELOAD)?;
    let children =
        fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).map_err(|_| RELOAD)?;
    Ok(children.split_whitespace().map(str::to_owned).collect())
}
fn reload() -> Result<()> {
    let previous = workers()?;
    if !crate::reload() {
        return Err(RELOAD);
    }
    for _ in 0..35 {
        std::thread::sleep(Duration::from_millis(100));
        if workers()?.difference(&previous).any(|pid| {
            fs::read(format!("/proc/{pid}/cmdline"))
                .is_ok_and(|b| b.starts_with(b"nginx: worker process"))
        }) {
            return Ok(());
        }
    }
    Err(RELOAD)
}

fn verify(active: bool) -> Result<()> {
    let dump = command("/usr/sbin/nginx", &["-T"], &[], "8").map_err(|_| MODULE)?;
    let text = String::from_utf8_lossy(&dump);
    let mut our = false;
    let mut found = false;
    let mut listener = false;
    for line in text.lines() {
        if let Some(path) = line.strip_prefix("# configuration file ") {
            our = path.trim_end_matches(':') == SNIPPET;
            found |= our;
            listener = false;
        } else if active && !our {
            for token in line
                .split('#')
                .next()
                .unwrap_or("")
                .split(|c: char| c.is_whitespace() || matches!(c, ';' | '{' | '}'))
                .filter(|t| !t.is_empty())
            {
                if listener && token.trim_matches(['\'', '"']).rsplit(':').next() == Some("443") {
                    return Err((
                        409,
                        "存在非托管的 Nginx 443 监听，请先迁移该站点或选择独立端口",
                    ));
                }
                listener = token == "listen";
            }
        }
    }
    if found != active || !crate::validated() {
        return Err(MODULE);
    }
    Ok(())
}

impl Change {
    pub(super) fn stage(i: &Instance, p: &Plan) -> Result<Self> {
        let old = Routes::of(&i.unit, &i.plan)?;
        let next = Routes::of(&i.unit, p)?;
        let mut change = Self::default();
        if old.names.is_empty() && next.names.is_empty() {
            return Ok(change);
        }
        if !ready() {
            return Err(MODULE);
        }
        let lock = fs::File::open(crate::POLICY).map_err(err)?;
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .map_err(|_| (409, "网站或证书正在更新，请稍后重试"))?;
        change.lock = Some(lock);
        let previous = current()?;
        if previous.as_ref() != (!old.names.is_empty()).then_some(&old) {
            return Err(DRIFT);
        }
        if next == old {
            return Ok(change);
        }
        let active = !next.names.is_empty();
        if active {
            if nodes::all(p)
                .iter()
                .any(|n| !n.disabled && nodes::port(&n.v["port"]) == 443)
            {
                return Err((
                    409,
                    "请先在现有 443 节点的更多操作中选择「与网站共享 443」，再新增共享节点",
                ));
            }
            let pid = service::property(&i.unit, "MainPID");
            for row in owners()?.lines() {
                if !row.contains("\"nginx\"")
                    && (pid.is_empty() || !row.contains(&format!("pid={pid},")))
                {
                    return Err(PORT);
                }
            }
        }
        for ent in fs::read_dir(crate::DIR).map_err(err)? {
            let path = ent.map_err(err)?.path();
            let Some(domain) = path.file_stem().and_then(|n| n.to_str()) else {
                continue;
            };
            if path.extension().and_then(|e| e.to_str()) != Some("conf") || !domain_valid(domain) {
                continue;
            }
            if !trusted(&path) {
                return Err(DRIFT);
            }
            let site = crate::load(domain)?;
            if !site.tls {
                continue;
            }
            next.check(&site)?;
            let src = fs::read_to_string(&path).map_err(err)?;
            let expected = if previous.is_some() { LOCAL } else { DIRECT };
            if src.matches(expected).count() != 1 {
                return Err(DRIFT);
            }
            if active != previous.is_some() {
                let new = src.replace(expected, if active { LOCAL } else { DIRECT });
                change.edits.push(Edit {
                    path,
                    old: Some(src),
                    new: Some(new),
                });
            }
        }
        change.edits.push(Edit {
            path: SNIPPET.into(),
            old: previous.map(|r| r.config()).transpose()?,
            new: active.then(|| next.config()).transpose()?,
        });
        let mut backup = BTreeMap::new();
        for e in &change.edits {
            backup.insert(&e.path, &e.old);
        }
        store(&i.home.join("previous-nginx"), &backup)?;
        let result = change
            .edits
            .iter()
            .try_for_each(|e| write(&e.path, &e.new))
            .and_then(|_| verify(active));
        if let Err(e) = result {
            change.rollback()?;
            return Err(e);
        }
        Ok(change)
    }
    pub(super) fn activate(&mut self) -> Result<()> {
        if self.edits.is_empty() {
            return Ok(());
        }
        self.reloaded = true;
        reload()?;
        if Path::new(SNIPPET).exists() && !owners()?.contains("\"nginx\"") {
            return Err(RELOAD);
        }
        Ok(())
    }
    pub(super) fn rollback(&self) -> Result<()> {
        for e in self.edits.iter().rev() {
            write(&e.path, &e.old)?
        }
        if self.reloaded {
            reload()?
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_names_only() {
        let mut v = json!({"protocol":"vless","streamSettings":{"network":"tcp","security":"reality","realitySettings":{"serverNames":["Node.example.org","alt.example.org"]}}});
        assert_eq!(names(&v, &Value::Null).unwrap().len(), 2);
        for invalid in [
            "",
            "127.0.0.1",
            "*.example.com",
            "host.test;include /etc/a",
            "default",
        ] {
            v["streamSettings"]["realitySettings"]["serverNames"] = json!([invalid]);
            assert!(names(&v, &Value::Null).is_err());
        }
    }
    #[test]
    fn site_alias_and_duplicate_sni_cannot_steal_a_route() {
        let mk = |tag: &str, port: u16| {
            json!({"tag":tag,"protocol":"vless","listen":"127.0.0.1","port":port,
            "streamSettings":{"security":"tls","sockopt":{"acceptProxyProtocol":true}}})
        };
        let mut p = Plan {
            bin: String::new(),
            files: BTreeMap::new(),
            meta: json!({"nodes":{
            "tag:a":{"shared":true,"sni":"node.example.org"},"tag:b":{"shared":true,"sni":"node.example.org"}}}),
        };
        p.files.insert(
            "a".into(),
            json!({"inbounds":[mk("a",24443),mk("b",24444)]}).to_string(),
        );
        assert_eq!(Routes::of(UNIT, &p).err(), Some(COLLISION));
        p.meta["nodes"]["tag:b"]["sni"] = json!("alt.example.org");
        let routes = Routes::of(UNIT, &p).unwrap();
        let site: crate::Site = serde_json::from_value(
            json!({"domain":"www.example.org","aliases":["alt.example.org"],
            "enabled":true,"tls":true,"revision":"demo"}),
        )
        .unwrap();
        assert_eq!(routes.check(&site).err(), Some(COLLISION));
        assert!(routes
            .config()
            .unwrap()
            .contains("node.example.org 127.0.0.1:24443;"));
    }
}

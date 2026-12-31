use super::*;
use std::net::{IpAddr, SocketAddr, TcpListener};
const LIVE: &str = "/etc/letsencrypt/live";
const CERT: Failure = (
    422,
    "证书无效、已过期、域名未匹配或私钥不一致，请检查完整 PEM 证书链",
);
const TARGET: Failure = (
    422,
    "没有合适的 HTTPS 目标，请添加可用且允许使用的域名。需支持 TLS 1.3、H2 和有效证书",
);
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let [x, y, z, _] = a.octets();
            !a.is_private()
                && !a.is_loopback()
                && !a.is_link_local()
                && !a.is_documentation()
                && x > 0
                && x < 224
                && !(x == 100 && (64..128).contains(&y))
                && !(x == 198 && (y == 18 || y == 19))
                && !(x == 192 && y == 0 && z == 0)
                && a.octets() != [168, 63, 129, 16]
        }
        IpAddr::V6(a) => {
            let [x, y, ..] = a.segments();
            (0x2000..0x4000).contains(&x)
                && x != 0x2002
                && !(x == 0x2001 && (y == 0xdb8 || y < 0x200))
        }
    }
}
pub fn public_address() -> Option<String> {
    let text = output("/usr/sbin/ip", &["-o", "addr", "show", "scope", "global"]);
    let mut ips: Vec<_> = text
        .split_whitespace()
        .filter_map(|field| field.split_once('/')?.0.parse::<IpAddr>().ok())
        .filter(|ip| public(*ip))
        .collect();
    ips.sort_by_key(|ip| ip.is_ipv6());
    ips.first().map(ToString::to_string)
}
fn site(domain: &str) -> bool {
    domain_valid(domain) && crate::load(domain).is_ok_and(|st| st.enabled)
}
fn resolve(domain: &str, port: u16, listen: u16) -> Result<SocketAddr> {
    if !domain_valid(domain) || port == 0 {
        return Err(TARGET);
    }
    if port == 443
        && site(domain)
        && crate::issued(domain)
        && listen != 443
        && output("/usr/bin/ss", &["-H", "-lntp", "sport", "=", "443"])
            .lines()
            .any(|row| row.contains("\"nginx\""))
    {
        return Ok(SocketAddr::from(([127, 0, 0, 1], 443)));
    }
    let hosts = output("/usr/bin/getent", &["ahosts", domain]);
    let ips: Vec<IpAddr> = hosts
        .lines()
        .filter_map(|l| l.split_whitespace().next()?.parse().ok())
        .collect();
    let local = output("/usr/sbin/ip", &["-o", "addr", "show"]);
    if ips.is_empty()
        || ips
            .iter()
            .any(|a| !public(*a) || local.contains(&format!("{a}/")))
    {
        return Err(TARGET);
    }
    Ok(SocketAddr::new(ips[0], port))
}
pub fn check_target(domain: &str, port: u16, listen: u16) -> Result<()> {
    resolve(domain, port, listen).map(|_| ())
}
fn measure(name: &str, port: u16, listen: u16) -> Result<u128> {
    if port != 443 {
        return Err(TARGET);
    }
    let addr = resolve(name, port, listen)?;
    let start = std::time::Instant::now();
    for _ in 0..2 {
        let tls = command(
            "/usr/bin/openssl",
            &[
                "s_client",
                "-connect",
                &addr.to_string(),
                "-servername",
                name,
                "-tls1_3",
                "-verify_hostname",
                name,
                "-verify_return_error",
                "-alpn",
                "h2",
            ],
            &[],
            "4",
        )
        .map_err(|_| TARGET)?;
        if !String::from_utf8_lossy(&tls).contains("ALPN protocol: h2") {
            return Err(TARGET);
        }
    }
    let ms = start.elapsed().as_millis() / 2;
    let ip = if addr.is_ipv6() {
        format!("[{}]", addr.ip())
    } else {
        addr.ip().to_string()
    };
    let code = output(
        "/usr/bin/curl",
        &[
            "-q",
            "--noproxy",
            "*",
            "--resolve",
            &format!("{name}:443:{ip}"),
            "-sSI",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code}",
            &format!("https://{name}/"),
        ],
    );
    if !code.starts_with('2') && !code.starts_with('4') {
        return Err(TARGET);
    }
    Ok(ms)
}
pub fn probe(d: &Value, instance: &Instance) -> Result<Value> {
    let mut names: Vec<String> = arr(&d["names"])
        .iter()
        .filter(|n| domain_valid(s(n)))
        .take(4)
        .map(|n| s(n).into())
        .collect();
    let saved = Path::new(ROOT).join("candidates");
    if d["remember"] == true && names.len() != arr(&d["names"]).len() {
        return Err((400, "请填写最多四个有效域名，每行一个，不包含协议或端口"));
    }
    if d["remember"] == true {
        store(&saved, &names)?
    } else if names.is_empty() {
        names = fs::read(&saved)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
    }
    let inputs = names.clone();
    if let Ok(files) = fs::read_dir(crate::DIR) {
        for f in files.flatten() {
            if let Some(name) = f.path().file_stem().and_then(|v| v.to_str()) {
                if names.len() < 4
                    && site(name)
                    && crate::issued(name)
                    && !names.iter().any(|x| x == name)
                {
                    names.push(name.into())
                }
            }
        }
    }
    // Existing REALITY targets from this managed instance can be reused.
    for node in nodes::all(&instance.plan) {
        if names.len() >= 4 {
            break;
        }
        let r = &node.v["streamSettings"]["realitySettings"];
        let addr = s(&r["target"]);
        let value = if addr.is_empty() { s(&r["dest"]) } else { addr };
        if let Some(host) = value.strip_suffix(":443").filter(|h| domain_valid(h)) {
            if !names.iter().any(|v| v == host) {
                names.push(host.to_owned());
            }
        }
    }
    let listen = d["port"].as_u64().unwrap_or(443) as u16;
    let mut results = Vec::new();
    for name in names {
        if let Ok(ms) = measure(&name, 443, listen) {
            results.push(json!({"name":name,"ms":ms}))
        }
    }
    results.sort_by_key(|x| x["ms"].as_u64());
    Ok(json!({"results":results,"names":inputs}))
}

fn valid_name(name: &str) -> bool {
    domain_valid(name) || name.parse::<IpAddr>().is_ok()
}
fn material(name: &str, cert: &[u8], key: &[u8], trusted_chain: bool) -> Result<Value> {
    if !valid_name(name)
        || cert.len() > 128 * 1024
        || key.len() > 64 * 1024
        || !cert.starts_with(b"-----BEGIN CERTIFICATE-----")
        || String::from_utf8_lossy(cert).contains("PRIVATE KEY")
    {
        return Err(CERT);
    }
    let openssl = |args: &[&str], bytes: &[u8]| {
        command("/usr/bin/openssl", args, bytes, "5").map_err(|_| CERT)
    };
    let pubkey = openssl(&["x509", "-pubkey", "-noout", "-checkend", "0"], cert)?;
    let actual = openssl(&["pkey", "-pubout", "-passin", "pass:"], key)?;
    if !pubkey.starts_with(&actual) {
        return Err(CERT);
    }
    let ip = name.parse::<IpAddr>().is_ok();
    let flag = if ip { "-checkip" } else { "-checkhost" };
    let reason = openssl(&["x509", "-noout", flag, name], cert)?;
    if !String::from_utf8_lossy(&reason).contains("does match") {
        return Err(CERT);
    }
    let san = openssl(&["x509", "-noout", "-ext", "subjectAltName"], cert)?;
    if !String::from_utf8_lossy(&san).contains(if ip { "IP Address:" } else { "DNS:" }) {
        return Err(CERT);
    }
    if trusted_chain {
        let tmp = Path::new(ROOT).join(revision()?);
        save(&tmp, cert, 0o600, 0)?;
        let result = openssl(
            &[
                "verify",
                "-purpose",
                "sslserver",
                "-untrusted",
                strpath(&tmp)?,
            ],
            cert,
        );
        let _ = fs::remove_file(tmp);
        result?;
    }
    let details = openssl(
        &["x509", "-noout", "-enddate", "-sha256", "-fingerprint"],
        cert,
    )?;
    let info = String::from_utf8_lossy(&details);
    let end = info
        .lines()
        .find_map(|l| l.strip_prefix("notAfter="))
        .ok_or(CERT)?;
    let fingerprint = info
        .lines()
        .find_map(|l| l.split_once("Fingerprint=").map(|(_, v)| v))
        .ok_or(CERT)?;
    Ok(json!({"expires":end,"fingerprint":fingerprint}))
}
fn read_pair(dir: &Path) -> Result<(Vec<u8>, Vec<u8>)> {
    let read = |file: &str| -> Result<Vec<u8>> {
        let path = dir.join(file).canonicalize().map_err(|_| CERT)?;
        if !trusted(&path) || !path.is_file() || path.metadata().map_err(err)?.len() > 128 * 1024 {
            return Err(CERT);
        }
        fs::read(path).map_err(|_| CERT)
    };
    Ok((read("fullchain.pem")?, read("privkey.pem")?))
}
fn source(i: &Instance, id: &str) -> Result<PathBuf> {
    let (kind, name) = id.split_once('/').ok_or(CERT)?;
    if !valid_name(name) {
        return Err(CERT);
    }
    match kind {
        "acme" => Ok(Path::new(LIVE).join(name)),
        "self" | "import" => Ok(i.home.join(kind).join(name)),
        _ => Err(CERT),
    }
}
fn list(i: &Instance, name: &str) -> Result<Value> {
    if !valid_name(name) {
        return Err(CERT);
    }
    let mut rows = vec![];
    for kind in ["acme", "import", "self"] {
        let dir = if kind == "acme" {
            PathBuf::from(LIVE)
        } else {
            i.home.join(kind)
        };
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten().take(128) {
            let label = entry.file_name().to_string_lossy().into_owned();
            if !valid_name(&label) {
                continue;
            }
            let Ok((cert, key)) = read_pair(&entry.path()) else {
                continue;
            };
            if let Ok(mut info) = material(name, &cert, &key, kind != "self") {
                info["id"] = json!(format!("{kind}/{label}"));
                if kind == "self" {
                    info["pem"] = json!(String::from_utf8_lossy(&cert))
                }
                info["epoch"] = json!(output("/usr/bin/date", &["-d", s(&info["expires"]), "+%s"])
                    .parse::<i64>()
                    .unwrap_or(0));
                rows.push(info)
            }
        }
    }
    rows.sort_by_key(|row| {
        (
            s(&row["id"]).starts_with("self/"),
            std::cmp::Reverse(row["epoch"].as_i64().unwrap_or(0)),
        )
    });
    Ok(json!({"certs":rows,"certbot":Path::new("/usr/bin/certbot").exists(),"webroot":site(name)}))
}
pub fn selected(i: &Instance, id: &str, name: &str) -> Result<Value> {
    let dir = source(i, id)?;
    let (cert, key) = read_pair(&dir)?;
    material(name, &cert, &key, !id.starts_with("self/"))?;
    mkdir(Path::new(ETC), 0o711)?;
    let folder = Path::new(ETC).join(&i.unit);
    mkdir(&folder, 0o711)?;
    let path = folder.join(hash(&cert));
    mkdir(&path, 0o711)?;
    let chain = path.join("fullchain.pem");
    let private = path.join("privkey.pem");
    save(&chain, &cert, 0o640, i.gid)?;
    save(&private, &key, 0o640, i.gid)?;
    if id.starts_with("acme/") {
        hook()?;
    }
    Ok(json!({"certificateFile":chain,"keyFile":private}))
}
pub fn pinned(file: &str) -> Option<String> {
    if !Path::new(file).starts_with(ETC) || !trusted(Path::new(file)) {
        return None;
    }
    let text = output(
        "/usr/bin/openssl",
        &["x509", "-in", file, "-noout", "-sha256", "-fingerprint"],
    );
    let pin = text.split_once('=')?.1.replace(':', "");
    (pin.len() == 64 && pin.bytes().all(|b| b.is_ascii_hexdigit())).then_some(pin)
}
pub fn expiry(v: &Value) -> Option<String> {
    let file = s(&v["streamSettings"]["tlsSettings"]["certificates"][0]["certificateFile"]);
    if !file.starts_with(ETC) || !trusted(Path::new(file)) {
        return None;
    }
    output(
        "/usr/bin/openssl",
        &["x509", "-in", file, "-noout", "-enddate"],
    )
    .strip_prefix("notAfter=")
    .map(str::to_string)
}
fn hook() -> Result<()> {
    let dir = Path::new("/etc/letsencrypt/renewal-hooks/deploy");
    fs::create_dir_all(dir).map_err(err)?;
    let script=b"#!/bin/sh\nset -eu\n[ -x /opt/armguard-v1/armguard-web ] || exit 0\nexec /usr/bin/systemd-run --quiet --collect --no-block /opt/armguard-v1/armguard-web --xray-renew\n";
    save(&dir.join("armguard-xray"), script, 0o755, 0)
}

fn sync(i: &Instance) -> Result<()> {
    let mut p = i.plan.clone();
    let mut changed = false;
    for n in nodes::all(&p) {
        let meta = &p.meta["nodes"][n.id()];
        let cert = s(&meta["cert"]);
        if !cert.starts_with("acme/") {
            continue;
        }
        let pair = selected(i, cert, s(&meta["sni"]))?;
        let original = &n.v["streamSettings"]["tlsSettings"]["certificates"][0];
        if pair["certificateFile"] == original["certificateFile"]
            && pair["keyFile"] == original["keyFile"]
        {
            continue;
        }
        if !s(&original["certificateFile"]).starts_with(ETC) {
            return Err(STALE);
        }
        if n.disabled {
            let rows = p.meta["disabled"].as_array_mut().ok_or(STALE)?;
            let row = rows.iter_mut().find(|x| x["inbound"] == n.v).ok_or(STALE)?;
            let c = &mut row["inbound"]["streamSettings"]["tlsSettings"]["certificates"][0];
            c["keyFile"] = pair["keyFile"].clone();
            c["certificateFile"] = pair["certificateFile"].clone();
        } else {
            let mut cfg = p.json(&n.file)?;
            let row = cfg["inbounds"]
                .as_array_mut()
                .ok_or(STALE)?
                .iter_mut()
                .find(|x| **x == n.v)
                .ok_or(STALE)?;
            let c = &mut row["streamSettings"]["tlsSettings"]["certificates"][0];
            c["keyFile"] = pair["keyFile"].clone();
            c["certificateFile"] = pair["certificateFile"].clone();
            p.put(&n.file, &cfg)?;
        }
        changed = true;
    }
    if changed {
        i.commit(p, false)?;
    }
    Ok(())
}
pub fn renew() -> Result<()> {
    if !enabled() {
        return Ok(());
    }
    let mut hold = lock();
    for _ in 0..48 {
        if hold.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_secs(5));
        hold = lock();
    }
    let _guard = hold?;
    let mut failed = false;
    for e in fs::read_dir(ROOT).map_err(err)?.flatten() {
        if !e.path().join("managed").exists() {
            continue;
        }
        let unit = e.file_name().to_string_lossy().into_owned();
        let marker = e.path().join("renew-error");
        if Instance::load(&unit).and_then(|i| sync(&i)).is_err() {
            failed = true;
            store(&marker, &true)?;
        } else {
            let _ = fs::remove_file(marker);
        }
    }
    publish()?;
    if failed {
        Err(CERT)
    } else {
        Ok(())
    }
}
pub fn handle(i: &Instance, action: &str, d: &Value) -> Result<Value> {
    if action == "certbot" {
        if !Path::new("/usr/bin/certbot").is_file() {
            for args in [
                vec!["update"],
                vec![
                    "-y",
                    "--no-install-recommends",
                    "--no-remove",
                    "install",
                    "certbot",
                ],
            ] {
                let mut job = vec![
                    "--quiet",
                    "--wait",
                    "--collect",
                    "--setenv=DEBIAN_FRONTEND=noninteractive",
                    "-p",
                    "RuntimeMaxSec=100",
                    "/usr/bin/apt-get",
                    "-o",
                    "Acquire::Retries=1",
                ];
                job.extend(args);
                command("/usr/bin/systemd-run", &job, &[], "108")
                    .map_err(|_| (502, "Certbot 安装未完成，请检查 APT 源或包管理锁"))?;
            }
        }
        return list(i, s(&d["domain"]));
    }
    if action == "sync" {
        sync(i)?;
        let _ = fs::remove_file(i.home.join("renew-error"));
        return Instance::load(&i.unit)?.inspect();
    }
    let name = s(&d["domain"]);
    if !valid_name(name) {
        return Err(CERT);
    }
    match action {
        "self" | "import" => {
            let (cert, key) = if action == "self" {
                let key = command(
                    "/usr/bin/openssl",
                    &[
                        "genpkey",
                        "-algorithm",
                        "EC",
                        "-pkeyopt",
                        "ec_paramgen_curve:P-256",
                    ],
                    &[],
                    "5",
                )?;
                let typ = if domain_valid(name) { "DNS" } else { "IP" };
                let cert = command(
                    "/usr/bin/openssl",
                    &[
                        "req",
                        "-new",
                        "-x509",
                        "-key",
                        "/dev/stdin",
                        "-subj",
                        "/CN=ArmGuard Xray",
                        "-addext",
                        &format!("subjectAltName={typ}:{name}"),
                        "-days",
                        "365",
                    ],
                    &key,
                    "5",
                )?;
                (cert, key)
            } else {
                (
                    s(&d["pem"]).as_bytes().to_vec(),
                    s(&d["key"]).as_bytes().to_vec(),
                )
            };
            material(name, &cert, &key, action == "import")?;
            let dir = i.home.join(action);
            mkdir(&dir, 0o700)?;
            let folder = dir.join(name);
            mkdir(&folder, 0o700)?;
            save(&folder.join("fullchain.pem"), &cert, 0o600, 0)?;
            save(&folder.join("privkey.pem"), &key, 0o600, 0)?;
        }
        "issue" => {
            if !domain_valid(name) || d["agree"] != true || Path::new(LIVE).join(name).exists() {
                return Err((409, "请确认域名及服务条款，已有证书请使用续期"));
            }
            if !Path::new("/usr/bin/certbot").exists() {
                return Err((409, "请先安装 Certbot，或使用自签、导入证书"));
            }
            if output("/usr/bin/getent", &["ahosts", name]).is_empty() {
                return Err((409, "域名尚未解析，请先核对 DNS 的 A 或 AAAA 记录"));
            }
            let mut args = vec![
                "certonly",
                "--non-interactive",
                "--agree-tos",
                "--register-unsafely-without-email",
                "--cert-name",
                name,
                "-d",
                name,
            ];
            if site(name) {
                args.extend(["--webroot", "-w", crate::ACME])
            } else if TcpListener::bind(("0.0.0.0", 80)).is_ok() {
                args.push("--standalone")
            } else {
                return Err((409, "80 端口被占用，请先在网站管理绑定此域名或导入证书"));
            }
            command("/usr/bin/certbot", &args, &[], "155").map_err(|_| {
                (
                    502,
                    "证书签发失败，请核对域名解析、公网 80 端口与 Certbot 日志",
                )
            })?;
            hook()?;
            ctl_timer()?;
        }
        "certs" => {}
        _ => return Err(INVALID),
    }
    list(i, name)
}
fn ctl_timer() -> Result<()> {
    command(
        "/usr/bin/systemctl",
        &["enable", "--now", "certbot.timer"],
        &[],
        "10",
    )
    .map(|_| ())
    .map_err(|_| (502, "证书已签发，但 Certbot 自动续期定时器未启用"))
}

// Publish only the earliest expiry and a failure flag to the unprivileged
// monitor. This avoids loading the core, keys or privileged broker on a timer.
pub fn publish() -> Result<()> {
    let mut expiry = None::<i64>;
    let mut failed = false;
    for entry in fs::read_dir(ROOT).map_err(err)?.flatten() {
        let home = entry.path();
        if !home.join("managed").exists() {
            continue;
        }
        failed |= home.join("renew-error").is_file();
        let Ok(i) = Instance::load(&entry.file_name().to_string_lossy()) else {
            continue;
        };
        for node in nodes::all(&i.plan) {
            if node.disabled {
                continue;
            }
            if let Some(end) = self::expiry(&node.v) {
                if let Ok(epoch) = output("/usr/bin/date", &["-d", &end, "+%s"]).parse::<i64>() {
                    expiry = Some(expiry.map_or(epoch, |n| n.min(epoch)));
                }
            }
        }
    }
    save(
        Path::new("/var/lib/armguard-xray-status.json"),
        &serde_json::to_vec(&json!({"expiry":expiry,"failed":failed})).map_err(|_| IO)?,
        0o644,
        0,
    )
}

pub fn affected(domain: &str) -> Vec<String> {
    let mut out = vec![];
    let Ok(entries) = fs::read_dir(ROOT) else {
        return out;
    };
    for entry in entries.flatten() {
        if !entry.path().join("managed").is_file() {
            continue;
        }
        let Ok(buf) = fs::read(entry.path().join("metadata")) else {
            continue;
        };
        let Ok(meta) = serde_json::from_slice::<Value>(&buf) else {
            continue;
        };
        if let Some(nodes) = meta["nodes"].as_object() {
            for n in nodes.values() {
                if n["cert"] == format!("acme/{domain}") {
                    out.push(s(&n["name"]).into())
                }
            }
        }
    }
    out
}

// Check the leaf served by changed managed TLS listeners, not only the PEM on disk.
pub fn live_matches(before: &Plan, after: &Plan) -> bool {
    let old = nodes::all(before);
    for node in nodes::all(after) {
        let v = &node.v;
        let st = &v["streamSettings"];
        let chain = s(&st["tlsSettings"]["certificates"][0]["certificateFile"]);
        if node.disabled
            || st["security"] != "tls"
            || !chain.starts_with(ETC)
            || s(&after.meta["nodes"][node.id()]["cert"]).is_empty()
        {
            continue;
        }
        if old.iter().any(|a| !a.disabled && a.v == node.v) && before.bin == after.bin {
            continue;
        }
        let ip = match s(&v["listen"]) {
            "0.0.0.0" | "" => "127.0.0.1".to_owned(),
            "::" => "[::1]".to_owned(),
            value => match value.parse::<IpAddr>() {
                Ok(IpAddr::V6(addr)) => format!("[{addr}]"),
                Ok(IpAddr::V4(addr)) => addr.to_string(),
                _ => return false,
            },
        };
        let port = if after.meta["nodes"][node.id()]["shared"] == true {
            443
        } else {
            v["port"].as_u64().unwrap_or(0)
        };
        let name = s(&after.meta["nodes"][node.id()]["sni"]);
        if !valid_name(name) || port == 0 {
            return false;
        }
        let Ok(pem) = command(
            "/usr/bin/openssl",
            &[
                "s_client",
                "-connect",
                &format!("{ip}:{port}"),
                "-servername",
                name,
                "-showcerts",
            ],
            &[],
            "3",
        ) else {
            return false;
        };
        let Ok(der) = command("/usr/bin/openssl", &["x509", "-outform", "DER"], &pem, "3") else {
            return false;
        };
        if !pinned(chain).is_some_and(|x| x.eq_ignore_ascii_case(&hash(&der))) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn excluded_probe_addresses() {
        for addr in [
            "0.0.0.0",
            "10.0.1.1",
            "172.22.0.1",
            "169.254.169.254",
            "100.100.100.200",
            "168.63.129.16",
            "127.0.0.1",
            "::ffff:127.0.0.1",
            "::1",
            "fe80::2",
            "fc00::1",
            "2001:db8::1",
        ] {
            assert!(!public(addr.parse().unwrap()), "{addr}");
        }
        assert!(public("1.1.1.1".parse().unwrap()));
    }
}

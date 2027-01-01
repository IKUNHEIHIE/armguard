//! On-demand REALITY recommendations. Only use operator-supplied names,
// managed sites, existing targets and domains with a local certificate.
use super::*;
use std::{
    collections::BTreeSet,
    net::IpAddr,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const TARGET: Failure = (422, "请检查目标域名和端口。目标不能指回本机节点或内网地址");
const TTL: u64 = 24 * 3600;
const MAX_TARGETS: usize = 8;
const REQUEST_SECS: u64 = 4;

#[derive(Default, Debug, Serialize, Deserialize)]
struct Network {
    ipv4: Option<IpAddr>,
    ipv6: Option<IpAddr>,
    region: Option<String>,
}

fn trace(text: &str, v6: bool) -> Option<(IpAddr, Option<String>)> {
    let ip: IpAddr = text
        .lines()
        .find_map(|l| l.strip_prefix("ip="))?
        .parse()
        .ok()?;
    if ip.is_ipv6() != v6 || !certs::public(ip) {
        return None;
    }
    let region = text
        .lines()
        .find_map(|l| l.strip_prefix("loc="))
        .filter(|r| r.len() == 2 && r.bytes().all(|b| b.is_ascii_uppercase()))
        .map(str::to_owned);
    Some((ip, region))
}

fn egress(v6: bool) -> Option<(IpAddr, Option<String>)> {
    // Never send candidate names, instance identifiers or client data.
    let raw = command(
        "/usr/bin/curl",
        &[
            "-q",
            "-fsS",
            "--noproxy",
            "*",
            if v6 { "-6" } else { "-4" },
            "--max-filesize",
            "4096",
            "--max-time",
            &REQUEST_SECS.to_string(),
            "https://www.cloudflare.com/cdn-cgi/trace",
        ],
        &[],
        &(REQUEST_SECS + 1).to_string(),
    )
    .ok()?;
    trace(std::str::from_utf8(&raw).ok()?, v6)
}

fn network() -> Network {
    std::thread::scope(|scope| {
        let v6 = scope.spawn(|| egress(true));
        let (ipv4, a) = egress(false)
            .map(|(ip, c)| (Some(ip), c))
            .unwrap_or_default();
        let (ipv6, b) = v6
            .join()
            .ok()
            .flatten()
            .map(|(ip, c)| (Some(ip), c))
            .unwrap_or_default();
        Network {
            ipv4,
            ipv6,
            region: a.or(b),
        }
    })
}

#[derive(Default, Serialize)]
struct Sites {
    // A local exception is only valid for a separately served HTTPS site.
    managed: BTreeSet<String>,
    occupied: BTreeSet<String>,
    nginx: bool,
    local: BTreeSet<IpAddr>,
    revisions: Vec<String>,
}

impl Sites {
    fn load() -> Result<Self> {
        let mut sites = Self::default();
        let addrs =
            command("/usr/sbin/ip", &["-o", "addr", "show"], &[], "2").map_err(|_| TARGET)?;
        sites.local = String::from_utf8_lossy(&addrs)
            .split_whitespace()
            .filter_map(|word| word.split_once('/')?.0.parse().ok())
            .collect();
        if sites.local.is_empty() {
            return Err(TARGET);
        }
        if let Some(routes) = crate::shared_443::current()? {
            sites.occupied.extend(routes.names.into_keys());
        }
        if let Ok(files) = fs::read_dir(crate::DIR) {
            for entry in files.flatten() {
                let path = entry.path();
                let Some(name) = path
                    .file_name()
                    .and_then(|f| f.to_str())
                    .and_then(|s| s.strip_suffix(".conf"))
                else {
                    continue;
                };
                if !domain_valid(name) || !trusted(&path) {
                    continue;
                }
                let Ok(site) = crate::load(name) else {
                    continue;
                };
                if !site.tls {
                    continue;
                }
                sites.revisions.push(site.revision);
                let usable = site.enabled && crate::issued(name);
                for n in std::iter::once(site.domain).chain(site.aliases) {
                    if usable && !sites.occupied.contains(&n) {
                        sites.managed.insert(n.clone());
                    }
                    sites.occupied.insert(n);
                }
            }
        }
        sites.revisions.sort();
        if !sites.managed.is_empty() {
            sites.nginx = crate::owners()
                .is_ok_and(|s| !s.trim().is_empty() && s.lines().all(|l| l.contains("\"nginx\"")));
        }
        Ok(sites)
    }
    fn independent(&self, name: &str, listen: u16) -> bool {
        listen != 0 && listen != 443 && self.nginx && self.managed.contains(name)
    }
    fn addresses(&self, name: &str, listen: u16, port: u16, net: &Network) -> Option<Vec<IpAddr>> {
        if port == 443 && listen == 443 && self.occupied.contains(name) {
            return None;
        }
        let bytes = command("/usr/bin/getent", &["ahosts", name], &[], "2").ok()?;
        let ips: Vec<IpAddr> = std::str::from_utf8(&bytes)
            .ok()?
            .lines()
            .filter_map(|line| line.split_whitespace().next()?.parse().ok())
            .collect();
        // The saved target uses the domain. Only use a loopback probe when
        // every address for that managed site actually leads back here.
        if port == 443
            && self.independent(name, listen)
            && !ips.is_empty()
            && ips
                .iter()
                .all(|ip| self.local.contains(ip) || Some(*ip) == net.ipv4 || Some(*ip) == net.ipv6)
        {
            return Some(vec![IpAddr::from([127, 0, 0, 1])]);
        }
        self.safe_addresses(&ips, net)
    }
    fn safe_addresses(&self, ips: &[IpAddr], net: &Network) -> Option<Vec<IpAddr>> {
        if ips.is_empty()
            || ips.iter().any(|ip| {
                !certs::public(*ip)
                    || self.local.contains(ip)
                    || Some(*ip) == net.ipv4
                    || Some(*ip) == net.ipv6
            })
        {
            return None;
        }
        // At most one address per family. Failure of the optional egress
        // service must not disable otherwise working stack(s).
        let v6_first = net.ipv4.is_none() && net.ipv6.is_some();
        Some(
            [v6_first, !v6_first]
                .into_iter()
                .filter_map(|v6| ips.iter().copied().find(|ip| ip.is_ipv6() == v6))
                .collect(),
        )
    }
}

fn cached(i: &Instance) -> Option<Value> {
    let path = i.home.join("recommendations");
    if !trusted(&path) || fs::metadata(&path).ok()?.len() > 32768 {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}
pub(super) fn check_target(i: &Instance, name: &str, port: u16, listen: u16) -> Result<()> {
    if !domain_valid(name) || port == 0 {
        return Err(TARGET);
    }
    let net = cached(i)
        .and_then(|v| serde_json::from_value(v["reply"]["network"].clone()).ok())
        .unwrap_or_default();
    Sites::load()?
        .addresses(name, listen, port, &net)
        .map(|_| ())
        .ok_or(TARGET)
}

fn inputs(d: &Value) -> Result<Vec<String>> {
    let saved = Path::new(ROOT).join("candidates");
    let mut list = arr(&d["names"]).to_vec();
    let remember = d["remember"] == true;
    if remember && !d["names"].is_array() {
        return Err(INVALID);
    }
    if !remember && list.is_empty() {
        list = fs::read(&saved)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
    if list.len() > 4 {
        return Err((400, "最多保存四个候选域名"));
    }
    let mut names = vec![];
    for item in list {
        let name = s(&item).trim().to_ascii_lowercase();
        if !domain_valid(&name) {
            return Err((400, "请填写最多四个有效域名，每行一个，不包含协议或端口"));
        }
        if !names.contains(&name) {
            names.push(name)
        }
    }
    if remember {
        store(&saved, &names)?
    }
    Ok(names)
}

#[derive(Serialize, Debug, PartialEq)]
struct Candidate {
    name: String,
    source: &'static str,
}
fn add(pool: &mut Vec<Candidate>, name: &str, source: &'static str) {
    let name = name.to_ascii_lowercase();
    if pool.len() < 128 && domain_valid(&name) && !pool.iter().any(|c| c.name == name) {
        pool.push(Candidate { name, source })
    }
}

fn candidates(plan: &Plan, sites: &Sites, names: &[String]) -> Vec<Candidate> {
    let mut pool = vec![];
    for name in names {
        add(&mut pool, name, "已保存")
    }
    for node in nodes::all(plan) {
        let r = &node.v["streamSettings"]["realitySettings"];
        let addr = r["target"].as_str().unwrap_or_else(|| s(&r["dest"]));
        if let Some(name) = addr.strip_suffix(":443") {
            add(&mut pool, name, "已有节点")
        }
    }
    for name in &sites.managed {
        add(&mut pool, name, "托管网站")
    }
    pool
}

// Only reuse exact locally certified names. Never enumerate wildcards,
// expand SAN lists, search neighbours or query third-party domain lists.
fn certified(pool: &mut Vec<Candidate>, dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut names: Vec<_> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| domain_valid(name))
        .collect();
    names.sort();
    for name in names.into_iter().take(MAX_TARGETS) {
        if pool.iter().any(|c| c.name == name) {
            continue;
        }
        let Ok(path) = dir.join(&name).join("fullchain.pem").canonicalize() else {
            continue;
        };
        if !trusted(&path)
            || !path.is_file()
            || fs::metadata(&path).map_or(true, |m| m.len() > 128 * 1024)
        {
            continue;
        }
        let Some(file) = path.to_str() else { continue };
        if let Ok(cert) = command(
            "/usr/bin/openssl",
            &[
                "x509",
                "-in",
                file,
                "-noout",
                "-checkend",
                "0",
                "-checkhost",
                &name,
            ],
            &[],
            "1",
        ) {
            if String::from_utf8_lossy(&cert).contains("does match") {
                add(pool, &name, "已有证书")
            }
        }
    }
}

fn sample(line: &str) -> Option<u64> {
    let mut f = line.split_whitespace();
    let status = f.next()?.parse::<u16>().ok()?;
    if !matches!(status, 200..=299 | 400..=499) || f.next()? != "2" {
        return None;
    }
    let seconds = f.next()?.parse::<f64>().ok()?;
    if !(0.0..=REQUEST_SECS as f64).contains(&seconds) {
        return None;
    }
    Some((seconds * 1000.0).ceil().max(1.0) as u64)
}

fn measure(name: &str, ip: IpAddr, until: Instant) -> Option<[u64; 2]> {
    let host = if ip.is_ipv6() {
        format!("[{ip}]")
    } else {
        ip.to_string()
    };
    let mut times = [0; 2];
    for t in &mut times {
        let timeout = until
            .saturating_duration_since(Instant::now())
            .as_secs_f32()
            .min(REQUEST_SECS as f32);
        if timeout < 0.1 {
            return None;
        }
        // Two independent HTTPS handshakes, normal chain and name checks.
        // Pin the validated address for both and never follow redirects.
        let out = command(
            "/usr/bin/curl",
            &[
                "-q",
                "--noproxy",
                "*",
                "--resolve",
                &format!("{name}:443:{host}"),
                "--max-time",
                &format!("{timeout:.2}"),
                "--tlsv1.3",
                "--http2",
                "-sSI",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code} %{http_version} %{time_appconnect}",
                &format!("https://{name}/"),
            ],
            &[],
            &(REQUEST_SECS + 1).to_string(),
        )
        .ok()?;
        *t = sample(std::str::from_utf8(&out).ok()?)?;
    }
    Some(times)
}

fn rank(times: [u64; 2]) -> (u64, u64) {
    let [a, b] = times;
    let mean = (a + b).div_ceil(2);
    (mean + a.abs_diff(b), mean)
}

fn compare(
    pool: &[&Candidate],
    sites: &Sites,
    listen: u16,
    net: &Network,
    until: Instant,
) -> Vec<Value> {
    let mut hits = vec![];
    for pair in pool.chunks(2) {
        if Instant::now() >= until {
            break;
        }
        std::thread::scope(|scope| {
            let handles: Vec<_> = pair
                .iter()
                .map(|c| {
                    scope.spawn(move || {
                        let ips = sites.addresses(&c.name, listen, 443, net)?;
                        let times = ips.into_iter().find_map(|ip| measure(&c.name, ip, until))?;
                        let (score, ms) = rank(times);
                        Some((score, json!({"name":c.name,"ms":ms,"source":c.source})))
                    })
                })
                .collect();
            for h in handles {
                if let Ok(Some(hit)) = h.join() {
                    hits.push(hit)
                }
            }
        })
    }
    hits.sort_by_key(|(score, _)| *score);
    hits.into_iter().take(4).map(|(_, v)| v).collect()
}

fn hit(cache: &Value, key: &str, now: u64) -> Option<Value> {
    let age = now.checked_sub(cache["at"].as_u64()?)?;
    let mut reply = cache["reply"].clone();
    if cache["key"] != key || age >= TTL || arr(&reply["results"]).is_empty() {
        return None;
    }
    reply["cached"] = json!(true);
    Some(reply)
}

pub(super) fn probe(d: &Value, i: &Instance) -> Result<Value> {
    let names = inputs(d)?;
    let listen = match d["port"] {
        Value::Null => 443,
        _ => nodes::port(&d["port"]),
    };
    if listen == 0 {
        return Err(INVALID);
    }
    let sites = Sites::load()?;
    let alternate = if listen == 443 && d["suggestPort"] == true && sites.nginx {
        nodes::free_port(&i.plan).filter(|&p| p != 443)
    } else {
        None
    };
    let mut pool = candidates(&i.plan, &sites, &names);
    certified(&mut pool, Path::new("/etc/letsencrypt/live"));
    certified(&mut pool, &i.home.join("import"));
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let key = hash(
        &serde_json::to_vec(&(
            include_str!("VERSION"),
            listen,
            alternate,
            &pool,
            &sites,
            &names,
        ))
        .map_err(|_| INVALID)?,
    );
    if d["refresh"] != true && d["remember"] != true {
        if let Some(reply) = cached(i).and_then(|v| hit(&v, &key, now)) {
            return Ok(reply);
        }
    }

    let net = network();
    let deadline = Instant::now() + Duration::from_secs(2 * REQUEST_SECS + 1);
    let private_slots = if alternate.is_some() { 2 } else { 0 };
    let direct: Vec<_> = pool
        .iter()
        .filter(|c| !sites.occupied.contains(&c.name) || sites.independent(&c.name, listen))
        .take(MAX_TARGETS - private_slots)
        .collect();
    let mut results = compare(&direct, &sites, listen, &net, deadline);
    let mut port = None;
    if let Some(p) = alternate.filter(|_| results.is_empty()) {
        let fallback: Vec<_> = pool
            .iter()
            .filter(|c| sites.independent(&c.name, p))
            .take(MAX_TARGETS - direct.len())
            .collect();
        results = compare(&fallback, &sites, p, &net, deadline);
        if !results.is_empty() {
            port = Some(p)
        }
    }
    let reply =
        json!({"names":names,"results":results,"network":net,"alternatePort":port,"cached":false});
    // Empty results are never reused, but the observed egress IPs still guard manual input.
    let _ = store(
        &i.home.join("recommendations"),
        &json!({"key":key,"at":now,"reply":reply}),
    );
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_diagnostics_cannot_supply_nonpublic_targets() {
        assert!(trace("ip=127.0.0.1\nloc=XX", false).is_none());
        assert!(trace("ip=8.8.8.8\nloc=US", true).is_none());
        assert_eq!(
            trace("ip=8.8.8.8\nloc=US", false).unwrap().1.as_deref(),
            Some("US")
        );
        assert_eq!(trace("ip=8.8.8.8\nloc=XX/yy", false).unwrap().1, None);
        let v4 = "8.8.8.8".parse().unwrap();
        let v6 = "2606:4700:4700::1111".parse().unwrap();
        let mut sites = Sites::default();
        let net = Network {
            ipv6: Some("2001:4860:4860::8888".parse().unwrap()),
            ..Network::default()
        };
        assert_eq!(
            sites.safe_addresses(&[v4, v4, v6], &net),
            Some(vec![v6, v4])
        );
        for bad in ["10.2.3.4", "169.254.169.254", "::1", "2001:4860:4860::8888"] {
            assert!(sites
                .safe_addresses(&[v4, bad.parse().unwrap()], &net)
                .is_none());
        }
        sites.local.insert(v4);
        assert!(sites.safe_addresses(&[v4, v6], &net).is_none());
    }

    #[test]
    fn discovery_reuses_existing_names_and_keeps_443_separate() {
        let mut sites = Sites {
            nginx: true,
            ..Sites::default()
        };
        sites.managed.insert("owned.example".into());
        sites
            .occupied
            .extend(["owned.example".into(), "busy.example".into()]);
        let p = Plan {
            bin: String::new(),
            meta: Value::Null,
            files: BTreeMap::from([(
                "conf".into(),
                json!({"inbounds":[
                    {"streamSettings":{"realitySettings":{"dest":"old.example:443"}}},
                    {"streamSettings":{"realitySettings":{"target":"first.example:443"}}},
                    {"streamSettings":{"realitySettings":{"target":"skip.example:8443"}}}
                ]})
                .to_string(),
            )]),
        };
        let pool = candidates(&p, &sites, &["FIRST.example".into()]);
        assert_eq!(
            pool.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["first.example", "old.example", "owned.example"]
        );
        assert!(!sites.independent("owned.example", 443));
        assert!(sites.independent("owned.example", 8443));
        assert!(sites
            .addresses("busy.example", 443, 443, &Network::default())
            .is_none());
        assert!(sites
            .addresses("owned.example", 443, 443, &Network::default())
            .is_none());
        sites.nginx = false;
        assert!(!sites.independent("owned.example", 8443));
    }

    #[test]
    fn rank_prefers_stable_tls_and_rejects_bad_heads() {
        for line in [
            "302 2 0.001",
            "200 1.1 0.01",
            "500 2 0.02",
            "200 2 NaN",
            "200 2 -1",
        ] {
            assert_eq!(sample(line), None);
        }
        assert_eq!(sample("200 2 0.0041"), Some(5));
        assert_eq!(sample("200 2 3.2"), Some(3200));
        assert_eq!(sample("200 2 4.1"), None);
        assert!(rank([23, 22]).0 < rank([5, 35]).0);
    }

    #[test]
    fn cache_is_bound_to_inputs_and_expires() {
        let mut cache =
            json!({"key":"k","at":50,"reply":{"results":[{"name":"a.example","ms":30}]}});
        assert_eq!(hit(&cache, "k", TTL + 49).unwrap()["cached"], true);
        assert!(hit(&cache, "changed", 60).is_none());
        assert!(hit(&cache, "k", TTL + 50).is_none());
        assert!(hit(&cache, "k", 1).is_none());
        cache["reply"]["results"] = json!([]);
        assert!(hit(&cache, "k", 51).is_none());
    }
}

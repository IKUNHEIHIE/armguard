//! A manual REALITY check uses only the submitted destination, SNI and port.
//! Saving shares the address checks, but never starts an HTTPS probe.
use super::*;
use std::{collections::BTreeSet, net::IpAddr};

const ADDRESS: Failure = (422, "目标指向本机、内网或保留地址，请核对域名解析");
const DNS: Failure = (422, "服务器无法解析目标域名，请检查域名和 DNS");
const CONNECT: Failure = (422, "服务器无法连接目标，请检查目标端口和网络");
const TIMEOUT: Failure = (422, "连接目标超时，请检查目标端口和网络");
const TOOL: Failure = (
    500,
    "检测工具不可用，请检查服务器的 curl 是否支持 TLS 1.3 和 HTTP/2",
);
const TLS: Failure = (
    422,
    "TLS 1.3 握手失败，请核对目标端口和 SNI，或更换支持 TLS 1.3 的目标",
);
const CERT: Failure = (422, "证书验证失败，请检查证书有效期、信任链和 SNI 是否匹配");
const H2: Failure = (422, "目标未协商 HTTP/2，请核对 SNI 或更换目标域名");

pub(super) struct Target<'a> {
    pub dest: &'a str,
    pub port: u16,
    pub listen: u16,
    sni: &'a str,
    host: &'a str,
    editing: &'a str,
}

impl<'a> Target<'a> {
    pub fn parse(d: &'a Value) -> Result<Self> {
        let dest = s(&d["dest"]);
        let sni = s(&d["sni"]);
        if !domain_valid(dest) || !domain_valid(sni) {
            return Err((400, "请填写有效的目标域名和 SNI，不含协议、端口或路径"));
        }
        let port = nodes::port(&d["destPort"]);
        let listen = if d["portMode"] == "shared" {
            443
        } else {
            nodes::port(&d["port"])
        };
        if port == 0 || listen == 0 {
            return Err((400, "目标端口和监听端口须为 1 至 65535 的整数"));
        }
        Ok(Self {
            dest,
            port,
            listen,
            sni,
            host: s(&d["host"]),
            editing: if d["clone"] == true { "" } else { s(&d["id"]) },
        })
    }

    // An existing shared node may check its own SNI. A clone cannot reuse it.
    fn owns_route(&self, i: &Instance, internal: u16) -> bool {
        !self.editing.is_empty()
            && i.plan.meta["nodes"][self.editing]["shared"] == true
            && nodes::all(&i.plan).iter().any(|n| {
                !n.disabled && n.id() == self.editing && nodes::port(&n.v["port"]) == internal
            })
    }

    // Only the exact, enabled HTTPS site may use a separate local listener.
    fn independent_site(&self, i: &Instance) -> Result<bool> {
        if self.listen != 443 && (self.port != 443 || self.sni != self.dest) {
            return Ok(false);
        }
        if let Some(routes) = crate::shared_443::current()? {
            if let Some(&internal) = routes.names.get(self.sni) {
                if self.listen == 443 && (routes.unit != i.unit || !self.owns_route(i, internal)) {
                    return Err(crate::shared_443::COLLISION);
                }
                return Ok(false);
            }
        }
        let Ok(files) = fs::read_dir(crate::DIR) else {
            return Ok(false);
        };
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
            if !site.tls || !(site.domain == self.sni || site.aliases.iter().any(|n| n == self.sni))
            {
                continue;
            }
            if self.listen == 443 {
                return Err(crate::shared_443::COLLISION);
            }
            return Ok(site.enabled
                && crate::issued(name)
                && crate::owners().is_ok_and(|s| {
                    !s.trim().is_empty() && s.lines().all(|l| l.contains("\"nginx\""))
                }));
        }
        Ok(false)
    }

    pub fn addresses(&self, i: &Instance) -> Result<Vec<IpAddr>> {
        let independent = self.independent_site(i)?;
        let addrs = command("/usr/sbin/ip", &["-o", "addr", "show"], &[], "2")
            .map_err(|_| (500, "无法读取服务器网络地址"))?;
        let local = String::from_utf8_lossy(&addrs)
            .split_whitespace()
            .filter_map(|word| word.split_once('/')?.0.parse().ok())
            .collect();
        let bytes =
            command("/usr/bin/getent", &["ahosts", self.dest], &[], "2").map_err(|_| DNS)?;
        let ips: Vec<IpAddr> = String::from_utf8_lossy(&bytes)
            .lines()
            .filter_map(|line| line.split_whitespace().next()?.parse().ok())
            .collect();
        self.safe_addresses(&ips, &local, independent)
    }

    fn safe_addresses(
        &self,
        ips: &[IpAddr],
        local: &BTreeSet<IpAddr>,
        independent: bool,
    ) -> Result<Vec<IpAddr>> {
        if ips.is_empty() {
            return Err(DNS);
        }
        if local.is_empty() {
            return Err((500, "无法确认服务器网络地址"));
        }
        if independent && ips.iter().all(|ip| local.contains(ip)) {
            return Ok(vec![IpAddr::from([127, 0, 0, 1])]);
        }
        let client_ip = self.host.parse::<IpAddr>().ok();
        let same_endpoint = self.host.eq_ignore_ascii_case(self.dest) && self.listen == self.port;
        if ips
            .iter()
            .any(|ip| !certs::public(*ip) || local.contains(ip))
            || (!independent && (same_endpoint || client_ip.is_some_and(|ip| ips.contains(&ip))))
        {
            return Err(ADDRESS);
        }
        // Keep resolver preference and try at most one address per family.
        let first = ips[0];
        let mut checked = vec![first];
        if let Some(ip) = ips.iter().find(|ip| ip.is_ipv6() != first.is_ipv6()) {
            checked.push(*ip);
        }
        Ok(checked)
    }

    fn measure(&self, ip: IpAddr) -> Result<u64> {
        let host = match ip {
            IpAddr::V4(ip) => ip.to_string(),
            IpAddr::V6(ip) => format!("[{ip}]"),
        };
        // Resolve only dest. Pin the checked address while using the supplied
        // SNI for TLS and certificate validation. Never follow a redirect.
        let (status, out) = command_status(
            "/usr/bin/curl",
            &[
                "-q",
                "--noproxy",
                "*",
                "--connect-to",
                &format!("::{host}:{}", self.port),
                "--max-time",
                "4",
                "--tlsv1.3",
                "--http2",
                "-sSI",
                "-o",
                "/dev/null",
                "-w",
                "%{http_version} %{time_appconnect}",
                &format!("https://{}:{}/", self.sni, self.port),
            ],
            &[],
            "5",
        )
        .map_err(|_| TOOL)?;
        sample(status.code(), &String::from_utf8_lossy(&out))
    }
}

fn sample(code: Option<i32>, line: &str) -> Result<u64> {
    match code {
        Some(0) => {}
        Some(7) => return Err(CONNECT),
        Some(28 | 124) => return Err(TIMEOUT),
        Some(35) => return Err(TLS),
        Some(51 | 60 | 77) => return Err(CERT),
        Some(2 | 4 | 126 | 127) => return Err(TOOL),
        _ => return Err((422, "目标未正常响应 HTTPS 请求，请检查目标端口和 SNI")),
    }
    let mut fields = line.split_whitespace();
    if fields.next() != Some("2") {
        return Err(H2);
    }
    let seconds = fields
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|s| (0.0..=4.0).contains(s))
        .ok_or(TOOL)?;
    Ok((seconds * 1000.0).ceil().max(1.0) as u64)
}

pub(super) fn probe(d: &Value, i: &Instance) -> Result<Value> {
    // Old offline pages send a discovery request on open. No lookup or write.
    if d.get("dest").is_none() && d["names"].is_array() {
        return Ok(json!({"names":[],"results":[]}));
    }
    let target = Target::parse(d)?;
    let mut failure = CONNECT;
    for ip in target.addresses(i)? {
        match target.measure(ip) {
            Ok(ms) => return Ok(json!({"ms":ms})),
            Err(e) if e == TOOL => return Err(e),
            Err(e) if failure == CONNECT || failure == TIMEOUT => failure = e,
            Err(_) => {}
        }
    }
    Err(failure)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_target_and_valid_ports_are_accepted() {
        let mut d = json!({"dest":"manual.example","destPort":8443,"sni":"sni.example","port":443,"id":"tag:current"});
        let t = Target::parse(&d).unwrap();
        assert_eq!(
            (t.dest, t.sni, t.port, t.listen, t.editing),
            ("manual.example", "sni.example", 8443, 443, "tag:current")
        );
        d["clone"] = json!(true);
        assert!(Target::parse(&d).unwrap().editing.is_empty());
        for (key, bad) in [
            ("dest", json!("")),
            ("dest", json!("https://site.example")),
            ("sni", json!("127.0.0.1")),
            ("destPort", json!(0)),
            ("port", json!(65536)),
        ] {
            let mut invalid = d.clone();
            invalid[key] = bad;
            assert!(Target::parse(&invalid).is_err());
        }
        assert!(Target::parse(&json!({"names":["ignored.example"]})).is_err());
    }

    #[test]
    fn address_checks_reject_private_mixed_and_self_targets() {
        let d = json!({"dest":"manual.example","destPort":443,"sni":"manual.example","host":"8.8.4.4","port":8443});
        let t = Target::parse(&d).unwrap();
        let v4 = "8.8.8.8".parse().unwrap();
        let v6 = "2606:4700:4700::1111".parse().unwrap();
        let local = BTreeSet::from(["1.1.1.1".parse().unwrap()]);
        assert_eq!(t.safe_addresses(&[], &local, false), Err(DNS));
        assert_eq!(
            t.safe_addresses(&[v6, v6, v4], &local, false),
            Ok(vec![v6, v4])
        );
        for bad in ["10.2.3.4", "169.254.169.254", "::1", "8.8.4.4", "1.1.1.1"] {
            assert_eq!(
                t.safe_addresses(&[v4, bad.parse().unwrap()], &local, false),
                Err(ADDRESS)
            );
        }
        assert_eq!(
            t.safe_addresses(&["1.1.1.1".parse().unwrap()], &local, true),
            Ok(vec![IpAddr::from([127, 0, 0, 1])])
        );
    }

    #[test]
    fn reports_tls_certificate_http2_and_network_errors_separately() {
        assert_eq!(sample(Some(0), "2 0.0041"), Ok(5));
        assert_eq!(sample(Some(0), "1.1 0.001"), Err(H2));
        assert_eq!(sample(Some(0), "2 NaN"), Err(TOOL));
        for (code, expected) in [
            (7, CONNECT),
            (28, TIMEOUT),
            (35, TLS),
            (60, CERT),
            (2, TOOL),
        ] {
            assert_eq!(sample(Some(code), "2 0.001"), Err(expected));
        }
    }
}

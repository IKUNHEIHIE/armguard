//! On-demand host diagnostics. Never infer public ingress from an outbound IP,
//! a listening socket, or the mere presence of an allow rule.
use super::{
    covers, detect_armguard_https_port, load_state, text, write_atomic, FirewallState, Result, BAD,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{fs, net::IpAddr, path::Path};

const SETTINGS: &str = "/etc/armguard-v1/network.json";
const INVALID: crate::Failure = (
    400,
    "请分别填写可用的 IPv4、IPv6 地址，不含端口、前缀或方括号",
);
#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(deny_unknown_fields, default)]
struct Addresses {
    ipv4: Option<IpAddr>,
    ipv6: Option<IpAddr>,
}

fn usable(ip: IpAddr) -> bool {
    !ip.is_unspecified()
        && !ip.is_loopback()
        && !ip.is_multicast()
        && match ip {
            IpAddr::V4(v) => !v.is_link_local() && !v.is_broadcast() && v.octets()[0] != 0,
            IpAddr::V6(v) => !v.is_unicast_link_local() && v.to_ipv4_mapped().is_none(),
        }
}
impl Addresses {
    fn validate(self) -> Result<Self> {
        if self.ipv4.is_some_and(|ip| !ip.is_ipv4() || !usable(ip))
            || self.ipv6.is_some_and(|ip| !ip.is_ipv6() || !usable(ip))
        {
            return Err(INVALID);
        }
        Ok(self)
    }
    fn load() -> Result<Self> {
        match fs::read(SETTINGS) {
            Ok(bytes) => serde_json::from_slice::<Self>(&bytes)
                .map_err(|_| INVALID)?
                .validate(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(crate::failure(e)),
        }
    }
    fn save(&self) -> Result<()> {
        write_atomic(
            Path::new(SETTINGS),
            &serde_json::to_vec(self).map_err(|_| BAD)?,
            0o600,
        )
    }
}

fn cmd(args: &[&str]) -> Option<String> {
    let args = [&["-k", "1", "3"][..], args].concat();
    text("/usr/bin/timeout", &args)
}
fn outbound(v6: bool) -> Option<IpAddr> {
    let url = if v6 {
        "https://api6.ipify.org"
    } else {
        "https://api.ipify.org"
    };
    let ip: IpAddr = cmd(&[
        "/usr/bin/curl",
        "-q",
        if v6 { "-6" } else { "-4" },
        "--noproxy",
        "*",
        "-fsS",
        "--max-time",
        "2",
        "--max-filesize",
        "80",
        url,
    ])?
    .parse()
    .ok()?;
    (ip.is_ipv6() == v6 && usable(ip)).then_some(ip)
}
fn egress() -> Addresses {
    std::thread::scope(|s| {
        let task = s.spawn(|| outbound(true));
        Addresses {
            ipv4: outbound(false),
            ipv6: task.join().unwrap_or(None),
        }
    })
}
fn interfaces() -> Vec<Value> {
    let raw = cmd(&["/usr/sbin/ip", "-j", "address", "show"]).unwrap_or_default();
    let rows = serde_json::from_str::<Vec<Value>>(&raw).unwrap_or_default();
    let mut out = vec![];
    for row in rows {
        if let Some(addrs) = row["addr_info"].as_array() {
            for a in addrs {
                if let Some(ip) = a["local"].as_str().and_then(|s| s.parse::<IpAddr>().ok()) {
                    out.push(json!({"name":row["ifname"],"ip":ip,"prefix":a["prefixlen"],"scope":a["scope"],"family":if ip.is_ipv6(){6}else{4}}));
                }
            }
        }
    }
    out
}
pub fn cli(install: bool) -> Result<()> {
    let mut manual = Addresses::load()?;
    if install {
        for (key, dest) in [
            ("ARMGUARD_PUBLIC_IPV4", &mut manual.ipv4),
            ("ARMGUARD_PUBLIC_IPV6", &mut manual.ipv6),
        ] {
            if let Ok(v) = std::env::var(key) {
                if !v.is_empty() {
                    *dest = Some(v.parse().map_err(|_| INVALID)?)
                }
            }
        }
        manual = manual.validate()?;
        if manual.ipv4.is_some() || manual.ipv6.is_some() {
            manual.save()?
        }
    }
    let auto = egress();
    for (family, given, found) in [(4, manual.ipv4, auto.ipv4), (6, manual.ipv6, auto.ipv6)] {
        if let Some(ip) = given.or(found) {
            println!(
                "{}{}={ip}",
                if given.is_some() { "manual" } else { "exit" },
                family
            )
        }
    }
    for item in interfaces() {
        let name = item["name"].as_str().unwrap_or_default();
        if name.starts_with("docker") || name.starts_with("br-") || name.starts_with("veth") {
            continue;
        }
        if let Some(ip) = item["ip"]
            .as_str()
            .and_then(|s| s.parse::<IpAddr>().ok())
            .filter(|ip| usable(*ip))
        {
            println!("lan{}={ip}", if ip.is_ipv4() { 4 } else { 6 })
        }
    }
    Ok(())
}

pub fn save(raw: &str) -> Result<Value> {
    let value = serde_json::from_str::<Addresses>(raw)
        .map_err(|_| INVALID)?
        .validate()?;
    value.save()?;
    Ok(json!(value))
}

fn managed(fw: &FirewallState, port: u16, protocol: &str, v6: bool) -> &'static str {
    if !fw.enabled {
        return "未开启";
    }
    let mut result = "默认拒绝";
    let mut limited = false;
    for r in fw.rules.iter().filter(|r| {
        r.direction == "in"
            && covers(&r.ports, port)
            && (r.ports == "all" || r.protocol == protocol || r.protocol == "tcp/udp")
    }) {
        if r.source != "all" {
            if r.source.split(',').any(|ip| ip.contains(':') == v6) {
                limited = true
            }
        } else if r.strategy == "deny" {
            return "拒绝";
        } else {
            result = "放行"
        }
    }
    if limited {
        "按来源限制"
    } else if fw.forwards.iter().any(|f| {
        f.src_port == port
            && (f.family == super::Family::Ipv6) == v6
            && f.protocols().contains(&protocol)
    }) {
        "存在转发"
    } else {
        result
    }
}

fn matching_ufw(status: &str, port: u16, proto: &str, v6: bool) -> Vec<String> {
    status
        .lines()
        .filter(|line| {
            let l = line.split('#').next().unwrap_or("");
            if l.contains("(v6)") != v6 || l.contains(" OUT ") || l.contains(" FWD ") {
                return false;
            }
            let spec = l.split_whitespace().next().unwrap_or("");
            let (ports, p) = spec.split_once('/').unwrap_or((spec, proto));
            (p == proto && covers(&ports.replace(':', "-"), port) || spec == "Anywhere")
                && ["ALLOW", "DENY", "REJECT", "LIMIT"]
                    .iter()
                    .any(|s| l.contains(s))
        })
        .take(30)
        .map(str::to_owned)
        .collect()
}
fn listeners(ss: &str, port: u16) -> Vec<String> {
    ss.lines()
        .filter_map(|l| l.split_whitespace().nth(3))
        .filter(|s| {
            s.rsplit_once(':')
                .is_some_and(|(_, p)| p.parse() == Ok(port))
        })
        .take(32)
        .map(str::to_owned)
        .collect()
}

pub fn report(target: &str, proto: &str, external: bool) -> Result<Value> {
    let port = target.parse::<u16>().ok().filter(|p| *p > 0).ok_or(BAD)?;
    let flag = match proto {
        "tcp" => "-lnt",
        "udp" => "-lnu",
        _ => return Err(BAD),
    };
    let fw = load_state()?;
    let ufw = cmd(&["/usr/sbin/ufw", "status", "verbose"]);
    let firewalld = cmd(&["/usr/bin/firewall-cmd", "--list-all-zones"]);
    let mut families = vec![];
    for v6 in [false, true] {
        let flag6 = if v6 { "-6" } else { "-4" };
        let ss = cmd(&["/usr/bin/ss", "-H", flag6, flag]);
        let routes = cmd(&["/usr/sbin/ip", flag6, "route", "show", "default"]);
        families.push(json!({
            "family":if v6{6}else{4},
            "listen":ss.as_deref().map(|s|listeners(s,port)),
            "route":routes,
            "policy":managed(&fw,port,proto,v6),
            "ufw":ufw.as_deref().map(|s|matching_ufw(s,port,proto,v6))
        }));
    }
    let (dns, observed) = if external {
        (
            Some(cmd(&["/usr/bin/getent", "hosts", "example.org"]).is_some()),
            Some(egress()),
        )
    } else {
        (None, None)
    };
    Ok(json!({
        "port":port,"protocol":proto,"families":families,"manual":Addresses::load()?,
        "interfaces":interfaces(),"https":detect_armguard_https_port(),"observed":observed,"dns":dns,
        "dual":fs::read_to_string("/proc/sys/net/ipv6/bindv6only").is_ok_and(|s|s.trim()=="0"),
        "ufw":ufw.map(|v|v.chars().take(20000).collect::<String>()),
        "firewalld":firewalld.map(|v|v.chars().take(20000).collect::<String>()),
        "nft":cmd(&["/usr/sbin/nft","list","tables"]),
        "fail2ban":cmd(&["/usr/bin/fail2ban-client","status"]),
        "docker":super::super::active("docker.service")
    }))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dual_stack_rules_do_not_leak_between_families() {
        let ufw="443/tcp ALLOW IN Anywhere\n443/tcp (v6) DENY IN Anywhere (v6)\n443/udp (v6) ALLOW IN Anywhere (v6)\n1443/tcp ALLOW IN Anywhere";
        assert_eq!(
            matching_ufw(ufw, 443, "tcp", true),
            ["443/tcp (v6) DENY IN Anywhere (v6)"]
        );
        assert_eq!(
            matching_ufw(ufw, 443, "tcp", false),
            ["443/tcp ALLOW IN Anywhere"]
        );
        assert!(matching_ufw(ufw, 80, "tcp", false).is_empty());
        assert_eq!(
            listeners(
                "LISTEN 0 100 [::]:443 [::]:*\nLISTEN 0 100 [::]:1443 [::]:*",
                443
            ),
            ["[::]:443"]
        );
    }
    #[test]
    fn reject_mismatched_and_local_addresses() {
        for ip in [
            "192.0.2.4",
            "::1",
            "::",
            "fe80::1",
            "::ffff:192.0.2.4",
            "ff02::1",
        ] {
            assert!(Addresses {
                ipv4: None,
                ipv6: Some(ip.parse().unwrap())
            }
            .validate()
            .is_err());
        }
        assert!(Addresses {
            ipv4: None,
            ipv6: Some("2001:db8::4".parse().unwrap())
        }
        .validate()
        .is_ok())
    }
}

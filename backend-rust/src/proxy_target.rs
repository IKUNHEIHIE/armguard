//! Parse the small subset of HTTP URLs that can safely appear in a proxy_pass
//! directive. Keep the administrator's hostname in site metadata and in TLS SNI.
use super::{text, Failure, Result};
use std::net::{IpAddr, Ipv6Addr, SocketAddr, ToSocketAddrs};

const INVALID: Failure = (400, "代理地址格式错误");
const PROTECTED: Failure = (400, "代理目标受保护");
const DNS: Failure = (400, "无法解析代理目标");

pub struct Target {
    host: String,
    port: u16,
    tls: bool,
    prefix: String,
}

impl Target {
    pub fn parse(input: &str) -> Result<Self> {
        let input = input.trim();
        if input.len() > 1024 || !input.is_ascii() {
            return Err(INVALID);
        }
        let (tls, rest) = match input.split_once("://") {
            Some((s, rest)) if s.eq_ignore_ascii_case("https") => (true, rest),
            Some((s, rest)) if s.eq_ignore_ascii_case("http") => (false, rest),
            Some(_) => return Err(INVALID),
            None => (false, input),
        };
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let mut prefix = String::new();
        if !path.is_empty() {
            for part in path.trim_end_matches('/').split('/') {
                if matches!(part, "" | "." | "..")
                    || !part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
                {
                    return Err(INVALID);
                }
                prefix.push('/');
                prefix.push_str(part);
            }
            prefix.push('/');
        }
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let (host, suffix) = v6.split_once(']').ok_or(INVALID)?;
            let ip = host.parse::<Ipv6Addr>().map_err(|_| INVALID)?;
            let port = if suffix.is_empty() {
                None
            } else {
                Some(suffix.strip_prefix(':').ok_or(INVALID)?)
            };
            (ip.to_string(), port)
        } else {
            let (host, port) = authority
                .split_once(':')
                .map_or((authority, None), |(h, p)| (h, Some(p)));
            if host.len() > 253
                || !host.split('.').all(|label| {
                    (1..=63).contains(&label.len())
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
                || (host.parse::<std::net::Ipv4Addr>().is_err()
                    && !host.bytes().any(|b| b.is_ascii_alphabetic()))
            {
                return Err(INVALID);
            }
            (host.to_ascii_lowercase(), port)
        };
        let port = match port {
            Some(p) if p.bytes().all(|b| b.is_ascii_digit()) => {
                p.parse::<u16>().map_err(|_| INVALID)?
            }
            Some(_) => return Err(INVALID),
            None if tls => 443,
            None => 80,
        };
        if port == 0 {
            return Err(INVALID);
        }
        if (18089..=18091).contains(&port) {
            return Err(PROTECTED);
        }
        let target = Self {
            host,
            port,
            tls,
            prefix,
        };
        if let Ok(ip) = target.host.parse() {
            target.check_ip(ip)?;
        }
        if target.url().len() > 1024 {
            return Err(INVALID);
        }
        Ok(target)
    }

    fn scheme(&self) -> &'static str {
        if self.tls {
            "https"
        } else {
            "http"
        }
    }

    fn authority(&self) -> String {
        let mut host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.port != (if self.tls { 443 } else { 80 }) {
            host.push_str(&format!(":{}", self.port));
        }
        host
    }

    pub fn url(&self) -> String {
        format!("{}://{}{}", self.scheme(), self.authority(), self.prefix)
    }

    pub fn check_site(&self, domain: &str, panels: &[String]) -> Result<()> {
        if panels.contains(&self.host) || (self.host == domain && matches!(self.port, 80 | 443)) {
            return Err(PROTECTED);
        }
        Ok(())
    }

    fn check_ip(&self, ip: IpAddr) -> Result<()> {
        let ip = ip.to_canonical();
        let reserved = match ip {
            IpAddr::V4(v) => {
                v.is_link_local()
                    || v.is_broadcast()
                    || v.octets()[0] == 0
                    || v.octets() == [100, 100, 100, 200]
            }
            IpAddr::V6(v) => {
                v.is_unicast_link_local() || v.segments() == [0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254]
            }
        };
        if reserved
            || ip.is_multicast()
            || ip.is_unspecified()
            || (ip.is_loopback() && self.port < 1024)
        {
            return Err(PROTECTED);
        }
        Ok(())
    }

    // Pin the checked address for this configuration. A reload must not silently
    // resolve a previously approved hostname to a different local service.
    pub fn directives(&self) -> Result<String> {
        let addresses = (self.host.as_str(), self.port)
            .to_socket_addrs()
            .map_err(|_| DNS)?;
        let addr = addresses.min_by_key(|a| a.is_ipv6()).ok_or(DNS)?;
        self.directives_for(addr.ip())
    }

    fn directives_for(&self, ip: IpAddr) -> Result<String> {
        self.check_ip(ip)?;
        let ip = ip.to_canonical();
        if ip.is_loopback() {
            let env = text(
                "/usr/bin/systemctl",
                &["show", "armguard-v1", "-p", "Environment", "--value"],
            )
            .ok_or(super::IO)?;
            for setting in env.split_whitespace() {
                if let Some((
                    "ARMGUARD_PORT" | "ARMGUARD_PREVIEW_PORT" | "ARMGUARD_TERMINAL_PORT",
                    p,
                )) = setting.split_once('=')
                {
                    if p.parse::<u16>() == Ok(self.port) {
                        return Err(PROTECTED);
                    }
                }
            }
        }
        let endpoint = SocketAddr::new(ip, self.port);
        let host = if self.host == "localhost" || self.host.parse::<IpAddr>().is_ok() {
            "$host".to_owned()
        } else {
            self.authority()
        };
        let mut result = format!(
            "proxy_pass {}://{endpoint}{};\n        proxy_set_header Host {host};",
            self.scheme(),
            self.prefix
        );
        if self.tls {
            result.push_str(&format!("\n        proxy_ssl_server_name on;\n        proxy_ssl_name {};\n        proxy_ssl_trusted_certificate /etc/ssl/certs/ca-certificates.crt;\n        proxy_ssl_verify on;\n        proxy_ssl_verify_depth 5;",self.host));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_and_render() {
        assert_eq!(
            Target::parse("192.168.0.12:3901").unwrap().url(),
            "http://192.168.0.12:3901"
        );
        assert_eq!(
            Target::parse("http://[::1]:3001").unwrap().url(),
            "http://[::1]:3001"
        );
        let t = Target::parse("HTTPS://API.example.org:8443/api/v1").unwrap();
        assert_eq!(t.url(), "https://api.example.org:8443/api/v1/");
        let s = t.directives_for("192.0.2.5".parse().unwrap()).unwrap();
        assert!(s.contains("proxy_pass https://192.0.2.5:8443/api/v1/;"));
        assert!(s.contains("proxy_ssl_name api.example.org;"));
        assert!(s.contains("Host api.example.org:8443;"));
        assert!(s.contains("proxy_ssl_verify on;"));
        assert!(t
            .directives_for("169.254.169.254".parse().unwrap())
            .is_err());
    }

    #[test]
    fn invalid_targets() {
        for s in [
            "",
            "ftp://host",
            "user:pass@site:443",
            "host:0",
            "host:65536",
            "host:80?x",
            "a/../b",
            "host:123;return",
            "site.org/$host",
            "a/x\nfoo",
            "a/b#x",
            "localhost:18089",
            "127.0.0.1:80",
            "169.254.169.254",
            "[::ffff:169.254.169.254]:8000",
            "[fd00:ec2::254]",
            "unix:/tmp/socket",
            "127.1:3000",
        ] {
            assert!(Target::parse(s).is_err(), "{s}");
        }
        assert!(Target::parse("https://app.example")
            .unwrap()
            .check_site("app.example", &[])
            .is_err());
    }
}

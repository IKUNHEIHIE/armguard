//! Only validated fields enter generated directives. An optional administrator
//! snippet lives outside the generated vhost and is never rewritten here.
use crate::{protocol::NginxOptions, Failure, Result, Site};
use std::{fmt::Write, process::Command, sync::OnceLock};

pub const INVALID: Failure = (
    422,
    "请检查代理超时、监听方式与请求头。每行一个“名称: 值”，不允许变量或保留字段",
);
pub const UNSUPPORTED: Failure = (409, "当前 Nginx 不支持所选 HTTP 协议，请检查版本和编译模块");
pub const MUX: Failure = (409, "共享 443 使用双栈监听，请先取消单栈或 HTTP/3 设置");

fn headers(raw: &str, request: bool) -> Result<String> {
    if raw.len() > 4096 || raw.lines().count() > 20 {
        return Err(INVALID);
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = String::new();
    for line in raw.lines().filter(|line| !line.trim().is_empty()) {
        let (name, value) = line.split_once(':').ok_or(INVALID)?;
        let name = name.trim();
        let value = value.trim();
        let key = name.to_ascii_lowercase();
        if name.is_empty()
            || name.len() > 64
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || value.is_empty()
            || !value
                .bytes()
                .all(|b| (32..=126).contains(&b) && !b"\"$\\{};".contains(&b))
            || !seen.insert(key.clone())
            || key.starts_with("x-forwarded-")
            || matches!(
                key.as_str(),
                "host"
                    | "connection"
                    | "upgrade"
                    | "content-length"
                    | "transfer-encoding"
                    | "x-real-ip"
                    | "forwarded"
                    | "authorization"
                    | "proxy-authorization"
                    | "cookie"
                    | "set-cookie"
                    | "x-content-type-options"
                    | "alt-svc"
            )
        {
            return Err(INVALID);
        }
        if request {
            writeln!(out, "        proxy_set_header {name} \"{value}\";").unwrap()
        } else {
            writeln!(out, "    add_header {name} \"{value}\" always;").unwrap()
        }
    }
    Ok(out)
}

pub fn options(site: &Site) -> Option<&NginxOptions> {
    site.nginx.as_ref()
}

pub fn proxy(o: &NginxOptions, socket: bool) -> Result<String> {
    let mut out = headers(&o.request_headers, true)?;
    for (key, val) in [
        ("connect", Some(o.connect.unwrap_or(5))),
        ("send", o.send),
        ("read", o.read.or(socket.then_some(300))),
    ] {
        if let Some(seconds) = val {
            if !(1..=3600).contains(&seconds) {
                return Err(INVALID);
            }
            writeln!(out, "        proxy_{key}_timeout {seconds}s;").unwrap()
        }
    }
    for (key, val) in [
        ("buffering", o.buffering),
        ("request_buffering", o.request_buffering),
    ] {
        if let Some(v) = val {
            writeln!(out, "        proxy_{key} {};", if v { "on" } else { "off" }).unwrap()
        }
    }
    Ok(out)
}

fn supported(http2: bool, http3: bool) -> bool {
    static BUILD: OnceLock<String> = OnceLock::new();
    let build = BUILD.get_or_init(|| {
        Command::new("/usr/sbin/nginx")
            .arg("-V")
            .output()
            .map(|x| String::from_utf8_lossy(&x.stderr).into_owned())
            .unwrap_or_default()
    });
    let version: Vec<u32> = build
        .split("nginx/")
        .nth(1)
        .unwrap_or("")
        .split('.')
        .take(3)
        .map(|v| {
            v.split(|c: char| !c.is_ascii_digit())
                .next()
                .unwrap_or("")
                .parse()
                .unwrap_or(0)
        })
        .collect();
    (!http2 || build.contains("--with-http_v2_module") && version.as_slice() >= &[1, 25, 1][..])
        && (!http3 || build.contains("--with-http_v3_module"))
}

pub fn tune(site: &Site, mut config: String) -> Result<String> {
    let Some(o) = options(site) else {
        return Ok(config);
    };
    if o.ipv4_only && o.ipv6_only {
        return Err(INVALID);
    }
    if site.tls && (o.http2 || o.http3) && !supported(o.http2, o.http3) {
        return Err(UNSUPPORTED);
    }
    let mut common = headers(&o.response_headers, false)?;
    if o.include {
        writeln!(
            common,
            "    include /etc/nginx/armguard/{}.d/*.inc;",
            site.domain
        )
        .unwrap();
    }
    if !common.is_empty() {
        config = config.replace(
            "    add_header X-Content-Type-Options",
            &format!("{common}    add_header X-Content-Type-Options"),
        );
    }
    let mut tls = String::new();
    if o.http2 {
        tls.push_str("    http2 on;\n")
    }
    if o.http3 {
        tls.push_str("    listen 443 quic;\n    listen [::]:443 quic;\n    add_header Alt-Svc 'h3=\":443\"; ma=86400' always;\n");
    }
    if !tls.is_empty() {
        config = config.replace(
            "    ssl_certificate ",
            &format!("{tls}    ssl_certificate "),
        );
    }
    if o.ipv4_only || o.ipv6_only {
        let prefix = if o.ipv4_only {
            "    listen [::]:"
        } else {
            "    listen "
        };
        config = config
            .split_inclusive('\n')
            .filter(|line| {
                !line.starts_with(prefix) || o.ipv6_only && line.starts_with("    listen [::]:")
            })
            .collect();
    }
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safe_headers_and_streaming() {
        let opts = NginxOptions {
            read: Some(600),
            buffering: Some(false),
            request_headers: "X-Request-Source: public".into(),
            ..Default::default()
        };
        let conf = proxy(&opts, true).unwrap();
        assert!(conf.contains("proxy_buffering off;") && conf.contains("proxy_read_timeout 600s;"));
        assert_eq!(conf.matches("proxy_read_timeout").count(), 1);
        for raw in [
            "X: $arg_hidden",
            "X-Real-IP: fake",
            "X: x\"; include /test;",
            "X: bad\rvalue",
            "Test: v\ntest: other",
            "Host: invalid",
        ] {
            assert!(headers(raw, true).is_err(), "{raw}");
        }
    }
}

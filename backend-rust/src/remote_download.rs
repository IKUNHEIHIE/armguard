//! Save a direct public HTTPS response into an unpublished staging file.
use super::*;
use std::{
    net::{Ipv4Addr, ToSocketAddrs},
    process::{Command, Stdio},
};
const BAD_URL: Failure = (
    400,
    "请使用公网 HTTPS 直链，限默认端口，不支持账号、重定向或内网地址",
);
const FAILED: Failure = (
    502,
    "下载失败，请检查直链、证书和网络。上限 256 MiB，最长 180 秒",
);
const LIMIT: u64 = 256 * 1024 * 1024;
fn public(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !matches!(a, 0 | 10 | 127 | 224..=255)
        && !matches!(
            (a, b),
            (100, 64..=127) | (169, 254) | (172, 16..=31) | (192, 168) | (198, 18..=19)
        )
        && !matches!(
            (a, b, c),
            (192, 0, 0 | 2) | (192, 88, 99) | (198, 51, 100) | (203, 0, 113)
        )
}
fn hostname(url: &str) -> Result<&str> {
    let (host, _) = url
        .strip_prefix("https://")
        .and_then(|s| s.split_once('/'))
        .ok_or(BAD_URL)?;
    if url.len() > 4096
        || !url
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\' | b'#'))
        || !crate::domain_valid(host)
        || !host
            .rsplit('.')
            .next()
            .is_some_and(|t| t.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        return Err(BAD_URL);
    }
    Ok(host)
}
pub(super) fn fetch(url: &str, file: &mut File) -> Result<()> {
    let host = hostname(url)?;
    let ip = (host, 443)
        .to_socket_addrs()
        .map_err(|_| BAD_URL)?
        .find_map(|a| match a.ip() {
            std::net::IpAddr::V4(ip) if public(ip) => Some(ip),
            _ => None,
        })
        .ok_or(BAD_URL)?;
    // Pin the validated address. No proxy, redirects, user config, cookies or URL in argv.
    let mut child = Command::new("/usr/bin/systemd-run")
        .env_clear()
        .args([
            "--quiet",
            "--pipe",
            "--wait",
            "--collect",
            "--property=DynamicUser=yes",
            "--property=NoNewPrivileges=yes",
            "--property=PrivateDevices=yes",
            "--property=ProtectHome=yes",
            "--property=MemoryMax=32M",
            "--property=RuntimeMaxSec=190",
            "/usr/bin/curl",
            "-q",
            "-fs",
            "-4",
            "--globoff",
            "--proto",
            "=https",
            "--noproxy",
            "*",
            "--max-time",
            "180",
            "--connect-timeout",
            "10",
            "--max-filesize",
            &LIMIT.to_string(),
            "--resolve",
            &format!("{host}:443:{ip}"),
            "-w",
            "%{http_code}",
            "--config",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| FAILED)?;
    let stream = (|| -> Result<u64> {
        writeln!(child.stdin.take().ok_or(FAILED)?, "url = \"{url}\"").map_err(|_| FAILED)?;
        let mut src = child.stdout.take().ok_or(FAILED)?.take(LIMIT + 4);
        let n = io::copy(&mut src, file).map_err(io_error)?;
        if !(3..=LIMIT + 3).contains(&n) {
            return Err(FAILED);
        }
        Ok(n)
    })();
    if stream.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|_| FAILED)?;
    let n = stream?;
    if !status.success() {
        return Err(FAILED);
    }
    file.seek(SeekFrom::End(-3)).map_err(io_error)?;
    let mut code = [0; 3];
    file.read_exact(&mut code).map_err(io_error)?;
    if &code != b"200" {
        return Err(FAILED);
    }
    file.set_len(n - 3).map_err(io_error)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_public_direct_urls() {
        for s in [
            "https://user@example.org/a",
            "http://example.org/a",
            "https://127.0.0.1/a",
            "https://example.org:80/a",
            "https://example.org/a\nx",
        ] {
            assert!(hostname(s).is_err())
        }
        assert_eq!(
            hostname("https://example.org/archive?x=1").unwrap(),
            "example.org"
        );
        for s in [
            "0.0.0.0",
            "127.0.0.1",
            "169.254.169.254",
            "192.168.1.1",
            "10.0.0.1",
            "100.64.1.1",
        ] {
            assert!(!public(s.parse().unwrap()))
        }
    }
}

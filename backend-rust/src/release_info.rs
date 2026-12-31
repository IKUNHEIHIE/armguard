//! On-demand stable release metadata. The panel never executes downloaded code.
use super::{active, run, Result};
use serde_json::{json, Value};
use std::process::{Command, Stdio};

const BASE: &str = "https://github.com/IKUNHEIHIE/MintPanel/releases";
const UNAVAILABLE: crate::Failure = (502, "无法读取 GitHub 正式版本，请稍后重试或查看发布页");
fn fetch(url: &str, extra: &[&str]) -> Result<String> {
    let out = Command::new("/usr/bin/curl")
        .args([
            "-q",
            "-fsS",
            "--max-time",
            "8",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-filesize",
            "4096",
        ])
        .args(extra)
        .arg(url)
        .stdin(Stdio::null())
        .output()
        .map_err(|_| UNAVAILABLE)?;
    if !out.status.success() || out.stdout.len() > 4096 {
        return Err(UNAVAILABLE);
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
fn version(s: &str) -> Result<[u32; 3]> {
    let mut parts = s.split('.');
    let mut numbers = [0; 3];
    for n in &mut numbers {
        let v = parts.next().ok_or(UNAVAILABLE)?;
        if !v.bytes().all(|b| b.is_ascii_digit()) {
            return Err(UNAVAILABLE);
        }
        *n = v.parse().map_err(|_| UNAVAILABLE)?;
    }
    if parts.next().is_some() {
        return Err(UNAVAILABLE);
    }
    Ok(numbers)
}
pub fn latest() -> Result<Value> {
    available(env!("CARGO_PKG_VERSION"), "linux.tar.gz")
}

pub(crate) fn plugin_latest(current: &str) -> Result<Value> {
    let asset = match std::env::consts::ARCH {
        "aarch64" => "xray-arm64",
        "x86_64" => "xray-amd64",
        "arm" => "xray-armv7",
        _ => return Err(UNAVAILABLE),
    };
    available(current, asset)
}

fn available(current: &str, suffix: &str) -> Result<Value> {
    let redirect = fetch(
        &format!("{BASE}/latest"),
        &["-I", "-o", "/dev/null", "-w", "%{redirect_url}"],
    )?;
    let tag = redirect
        .strip_prefix(&format!("{BASE}/tag/v"))
        .ok_or(UNAVAILABLE)?;
    let stable = version(tag)?;
    let local = version(current.split('-').next().ok_or(UNAVAILABLE)?)?;
    let newer = stable > local || stable == local && current.contains('-');
    if !newer {
        return Ok(json!({"version":tag,"newer":false}));
    }
    let asset = format!("armguard-v{tag}-{suffix}");
    let url = format!("{BASE}/download/v{tag}/{asset}");
    let checksum = fetch(&format!("{url}.sha256"), &["-L", "--max-redirs", "3"])?;
    let mut fields = checksum.split_whitespace();
    let hash = fields.next().ok_or(UNAVAILABLE)?;
    if hash.len() != 64
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
        || fields.next() != Some(asset.as_str())
        || fields.next().is_some()
    {
        return Err(UNAVAILABLE);
    }
    Ok(json!({"version":tag,"newer":true,"url":url,"hash":hash}))
}
pub fn start(requested: &str, digest: &str, job: &str) -> Result<Value> {
    let job = if job.is_empty() { "0" } else { job };
    if job.parse::<u64>().is_err() {
        return Err(UNAVAILABLE);
    }
    let release = latest()?;
    if release["newer"] != true || release["version"] != requested || release["hash"] != digest {
        return Err((409, "版本或校验值已变化，请重新检查更新"));
    }
    let url = release["url"].as_str().ok_or(UNAVAILABLE)?;
    if !run(
        "/usr/bin/systemd-run",
        &[
            "--quiet",
            "--collect",
            "--unit=armguard-online-update",
            "/usr/local/bin/armguard",
            "online-update",
            url,
            digest,
            requested,
            job,
        ],
    ) {
        return Err((409, "升级未启动，请检查是否已有任务正在运行"));
    }
    Ok(json!({"state":"running","version":requested}))
}
pub fn status() -> Value {
    let data = std::fs::read_to_string("/run/armguard-update.status").unwrap_or_default();
    let (state, tag) = data.trim().split_once(' ').unwrap_or(("idle", ""));
    let state = if active("armguard-online-update.service") {
        "running"
    } else if state == "running" {
        "failed"
    } else {
        state
    };
    json!({"state":state,"version":tag})
}
#[cfg(test)]
mod tests {
    #[test]
    fn stable_version_only() {
        assert!(super::version("1.10.0").unwrap() > super::version("1.9.8").unwrap());
        for tag in ["1.0", "v1.2.3", "1.0.0-rc.1", "1.0.0/asset"] {
            assert!(super::version(tag).is_err())
        }
    }
}

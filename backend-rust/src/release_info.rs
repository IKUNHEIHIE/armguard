//! On-demand stable release metadata. The panel never executes downloaded code.
use super::{active, run, Result};
use serde_json::{json, Value};
use std::process::{Command, Stdio};

const BASE: &str = "https://github.com/IKUNHEIHIE/MintPanel/releases";
const UNAVAILABLE: crate::Failure = (502, "无法读取 GitHub 正式版本，请稍后重试或查看发布页");
fn fetch(url: &str, extra: &[&str]) -> Result<String> {
    fetch_limited(url, extra, 4096)
}
fn fetch_limited(url: &str, extra: &[&str], limit: usize) -> Result<String> {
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
            &limit.to_string(),
        ])
        .args(extra)
        .arg(url)
        .stdin(Stdio::null())
        .output()
        .map_err(|_| UNAVAILABLE)?;
    if !out.status.success() || out.stdout.len() > limit {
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
// Plugin releases never become the panel's Latest. Only protocol 1 assets
// from a published stable xray-v1.* release are eligible for online updates.
fn plugin_tag(rows: &[Value]) -> Option<&str> {
    rows.iter()
        .filter(|row| row["draft"] == false && row["prerelease"] == false)
        .filter_map(|row| row["tag_name"].as_str()?.strip_prefix("xray-v"))
        .filter_map(|tag| Some((version(tag).ok()?, tag)))
        .filter(|(v, tag)| v[0] == 1 && format!("{}.{}.{}", v[0], v[1], v[2]) == *tag)
        .max_by_key(|(v, _)| *v)
        .map(|(_, tag)| tag)
}
pub(crate) fn plugin_latest(current: &str) -> Result<Value> {
    const API: &str = "https://api.github.com/repos/IKUNHEIHIE/MintPanel/releases";
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "amd64",
        "arm" => "armv7",
        _ => return Err(UNAVAILABLE),
    };
    // Stable plugin tags are published in increasing order. Bound the
    // history lookup even if the repository contains only panel releases.
    for page in 1..=4 {
        let raw = fetch_limited(
            &format!("{API}?per_page=12&page={page}"),
            &["--compressed"],
            2 * 1024 * 1024,
        )
        .map_err(|_| {
            (
                502,
                "无法检查管理插件更新，请检查 GitHub API 连接或请求限额",
            )
        })?;
        let rows: Vec<Value> = serde_json::from_str(&raw).map_err(|_| UNAVAILABLE)?;
        if let Some(tag) = plugin_tag(&rows) {
            let asset = format!("mintpanel-xray-v{tag}-{arch}");
            return available(current, tag, &format!("xray-v{tag}"), &asset);
        }
        if rows.len() < 12 {
            return Ok(json!({"version":current,"newer":false}));
        }
    }
    Err(UNAVAILABLE)
}

pub fn latest() -> Result<Value> {
    let redirect = fetch(
        &format!("{BASE}/latest"),
        &["-I", "-o", "/dev/null", "-w", "%{redirect_url}"],
    )?;
    let tag = redirect
        .strip_prefix(&format!("{BASE}/tag/v"))
        .ok_or(UNAVAILABLE)?;
    version(tag)?;
    available(
        env!("CARGO_PKG_VERSION"),
        tag,
        &format!("v{tag}"),
        &format!("armguard-v{tag}-linux.tar.gz"),
    )
}
fn available(current: &str, tag: &str, release: &str, asset: &str) -> Result<Value> {
    let stable = version(tag)?;
    let local = version(current.split('-').next().ok_or(UNAVAILABLE)?)?;
    let newer = stable > local || stable == local && current.contains('-');
    if !newer {
        return Ok(json!({"version":tag,"newer":false}));
    }
    let url = format!("{BASE}/download/{release}/{asset}");
    let checksum = fetch(&format!("{url}.sha256"), &["-L", "--max-redirs", "3"])?;
    let hash = digest(&checksum, asset)?;
    Ok(json!({"version":tag,"newer":true,"url":url,"hash":hash}))
}
fn digest<'a>(checksum: &'a str, asset: &str) -> Result<&'a str> {
    let mut fields = checksum.split_whitespace();
    let hash = fields.next().ok_or(UNAVAILABLE)?;
    if hash.len() != 64
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
        || fields.next() != Some(asset)
        || fields.next().is_some()
    {
        return Err(UNAVAILABLE);
    }
    Ok(hash)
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
    fn plugin_channel_is_separate() {
        use serde_json::json;
        let mut rows = vec![
            json!({"tag_name":"v1.99.0","draft":false,"prerelease":false}),
            json!({"tag_name":"xray-v1.90.0","draft":true,"prerelease":false}),
            json!({"tag_name":"xray-v1.90.0","draft":false,"prerelease":true}),
            json!({"tag_name":"xray-v1.90.0-beta.1","draft":false,"prerelease":false}),
            json!({"tag_name":"xray-v2.0.0","draft":false,"prerelease":false}),
            json!({"tag_name":"xray-v1.5.0/path","draft":false,"prerelease":false}),
        ];
        assert!(super::plugin_tag(&rows).is_none());
        for tag in ["xray-v1.4.1", "xray-v1.10.0", "xray-v1.9.9"] {
            rows.push(json!({"tag_name":tag,"draft":false,"prerelease":false}));
        }
        assert_eq!(super::plugin_tag(&rows), Some("1.10.0"));
        assert_eq!(
            super::available("1.5.0", "1.4.1", "", "").unwrap()["newer"],
            false
        );
        let hash = "f".repeat(64);
        let checksum = format!("{hash}  mintpanel-xray-v1.4.1-amd64");
        assert!(super::digest(&checksum, "mintpanel-xray-v1.4.1-arm64").is_err());
        assert_eq!(
            super::digest(&checksum, "mintpanel-xray-v1.4.1-amd64").unwrap(),
            hash
        );
    }
    #[test]
    fn stable_version_only() {
        assert!(super::version("1.10.0").unwrap() > super::version("1.9.8").unwrap());
        for tag in ["1.0", "v1.2.3", "1.0.0-rc.1", "1.0.0/asset"] {
            assert!(super::version(tag).is_err())
        }
    }
}

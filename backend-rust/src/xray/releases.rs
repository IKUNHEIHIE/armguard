use super::*;
const API: &str = "https://api.github.com/repos/XTLS/Xray-core/releases";
const INVALID_RELEASE: Failure = (502, "GitHub 返回的 Xray 发布信息格式异常，请稍后重试");
const TIMEOUT: Failure = (504, "读取 GitHub 上的 Xray 发布信息超时，请稍后重试");
const UNAVAILABLE: Failure = (502, "GitHub 发布服务暂时不可用，请稍后重试");
const RATE_LIMIT: Failure = (429, "GitHub API 请求已达限额，请稍后重试");
const CORRUPT: Failure = (422, "官方校验摘要缺失或文件校验失败，已取消安装");
fn asset(arch: &str) -> Result<&'static str> {
    match arch {
        "x86_64" => Ok("Xray-linux-64.zip"),
        "aarch64" => Ok("Xray-linux-arm64-v8a.zip"),
        _ => Err((400, "当前 Xray 插件仅支持 Linux AMD64 和 ARM64")),
    }
}
fn tag(v: &str) -> bool {
    v.starts_with('v')
        && v.len() < 48
        && v.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        && !v.contains("..")
}
fn response(code: Option<i32>, mut body: Vec<u8>) -> Result<Vec<u8>> {
    match code {
        Some(0) => {}
        Some(28 | 124) => return Err(TIMEOUT),
        Some(18 | 56 | 92) => return Err(UNAVAILABLE),
        Some(6) => return Err((502, "无法解析 GitHub 域名，请检查服务器 DNS")),
        Some(60) => return Err((502, "GitHub 证书校验失败，请检查系统时间和 CA 证书")),
        Some(63) => return Err((502, "GitHub 发布信息超出大小限制")),
        _ => return Err((502, "连接 GitHub 失败，请检查服务器出站网络和 curl")),
    }
    // curl appends the final HTTP status after the decompressed response.
    let end = body.len().checked_sub(3).ok_or(INVALID_RELEASE)?;
    match &body[end..] {
        b"200" => {
            body.truncate(end);
            Ok(body)
        }
        b"429" => Err(RATE_LIMIT),
        b"403" => {
            let message = serde_json::from_slice::<Value>(&body[..end]).unwrap_or_default();
            if s(&message["message"])
                .to_ascii_lowercase()
                .contains("rate limit")
            {
                return Err(RATE_LIMIT);
            }
            Err((502, "GitHub 拒绝访问发布信息（HTTP 403）"))
        }
        b"404" => Err((502, "GitHub 上未找到该版本或校验文件")),
        b"408" | b"504" => Err(TIMEOUT),
        b"500" | b"502" | b"503" => Err(UNAVAILABLE),
        _ => Err(INVALID_RELEASE),
    }
}
fn fetch_once(url: &str) -> Result<Vec<u8>> {
    let (status, body) = command_status(
        "/usr/bin/curl",
        &[
            "-q",
            "-sSL",
            "--compressed",
            "--write-out",
            "%{http_code}",
            "--proto",
            "=https",
            "--max-filesize",
            "4194304",
            "--connect-timeout",
            "6",
            url,
        ],
        &[],
        "15",
    )
    .map_err(|_| (502, "无法读取发布信息，请检查 curl 和响应大小"))?;
    response(status.code(), body)
}
fn fetch(url: &str) -> Result<Vec<u8>> {
    // Each attempt gets a fresh pipe. A retry must not append to a partial JSON response.
    match fetch_once(url) {
        Err(TIMEOUT | UNAVAILABLE) => {
            std::thread::sleep(Duration::from_secs(1));
            fetch_once(url)
        }
        result => result,
    }
}
fn describe(r: &Value, name: &str) -> Option<Value> {
    let v = s(&r["tag_name"]);
    if !tag(v) || r["draft"] != false {
        return None;
    }
    let assets = arr(&r["assets"]);
    let file = assets.iter().find(|a| a["name"] == name)?;
    let digest = s(&file["digest"]).strip_prefix("sha256:").unwrap_or("");
    let sum = assets.iter().any(|a| a["name"] == format!("{name}.dgst"));
    if !sum && digest.len() != 64 {
        return None;
    }
    Some(
        json!({"version":v,"preview":r["prerelease"],"date":r["published_at"],"size":file["size"],"sha256":digest,"hasSum":sum}),
    )
}
pub fn list(page: u64) -> Result<Value> {
    if !(1..=100).contains(&page) {
        return Err(INVALID);
    }
    let name = asset(std::env::consts::ARCH)?;
    let raw = fetch(&format!("{API}?per_page=12&page={page}"))?;
    let rows: Vec<Value> = serde_json::from_slice(&raw).map_err(|_| INVALID_RELEASE)?;
    let versions: Vec<_> = rows.iter().filter_map(|r| describe(r, name)).collect();
    Ok(json!({"versions":versions,"more":rows.len()==12,"asset":name}))
}
fn verify(sum: &str, digest: &str) -> bool {
    sum.lines().any(|l| {
        let l = l.to_ascii_lowercase();
        (l.starts_with("sha2-256") || l.starts_with("sha256"))
            && l.split(|c: char| !c.is_ascii_hexdigit())
                .any(|w| w == digest && w.len() == 64)
    })
}
struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
pub fn download(d: &Value, unit: &str) -> Result<String> {
    let v = s(&d["version"]);
    if !tag(v) {
        return Err(INVALID);
    }
    let name = asset(std::env::consts::ARCH)?;
    let raw = fetch(&format!("{API}/tags/{v}"))?;
    let metadata = serde_json::from_slice(&raw).map_err(|_| INVALID_RELEASE)?;
    let row = describe(&metadata, name).ok_or(CORRUPT)?;
    if row["version"] != v || row["preview"] == true && d["preview"] != true {
        return Err(INVALID);
    }
    let url = format!("https://github.com/XTLS/Xray-core/releases/download/{v}/{name}");
    mkdir(Path::new(OPT), 0o755)?;
    let dir = Path::new(OPT).join(unit);
    mkdir(&dir, 0o755)?;
    let archive = Scratch(Path::new(ROOT).join(revision()?));
    command(
        "/usr/bin/curl",
        &[
            "-q",
            "-fsSL",
            "--proto",
            "=https",
            "--max-filesize",
            "83886080",
            "--connect-timeout",
            "10",
            "--retry",
            "1",
            "-o",
            strpath(&archive.0)?,
            &url,
        ],
        &[],
        "105",
    )
    .map_err(|_| (502, "下载 Xray 内核失败，请检查服务器网络和磁盘空间"))?;
    let mut file = fs::File::open(&archive.0).map_err(err)?;
    let mut h = Sha256::new();
    let n = std::io::copy(&mut file, &mut h).map_err(err)?;
    let digest = format!("{:x}", h.finalize());
    if row["size"] != n {
        return Err(CORRUPT);
    }
    if row["hasSum"] == true {
        let sum = fetch(&format!("{url}.dgst"))?;
        if !verify(&String::from_utf8_lossy(&sum), &digest) {
            return Err(CORRUPT);
        }
    } else if s(&row["sha256"]).is_empty() {
        return Err(CORRUPT);
    }
    if !s(&row["sha256"]).is_empty() && row["sha256"] != digest {
        return Err(CORRUPT);
    }
    let mut zip = zip::ZipArchive::new(file).map_err(|_| CORRUPT)?;
    let mut bin = zip.by_name("xray").map_err(|_| CORRUPT)?;
    if !bin.is_file() || bin.is_symlink() || bin.size() > 128 * 1024 * 1024 {
        return Err(CORRUPT);
    }
    let dest = dir.join(format!("xray-{v}-{}", &digest[..16]));
    let tmp = Scratch(dir.join(revision()?));
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp.0)
        .map_err(err)?;
    let size = bin.size();
    if std::io::copy(&mut (&mut bin).take(size + 1), &mut out).map_err(|_| CORRUPT)? != size {
        return Err(CORRUPT);
    }
    out.set_permissions(fs::Permissions::from_mode(0o755))
        .map_err(err)?;
    out.sync_all().map_err(err)?;
    drop(out);
    if dest.exists() {
        // Never replace the inode a running service is using.
        let file_hash = |p: &Path| -> Result<_> {
            if !trusted(p) {
                return Err(CORRUPT);
            }
            let mut h = Sha256::new();
            std::io::copy(&mut fs::File::open(p).map_err(err)?, &mut h).map_err(err)?;
            Ok(h.finalize())
        };
        if file_hash(&dest)? != file_hash(&tmp.0)? {
            return Err(CORRUPT);
        }
    } else {
        fs::rename(&tmp.0, &dest).map_err(err)?;
    }
    Ok(strpath(&dest)?.into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_responses() {
        let parse = |text: &str| response(Some(0), text.as_bytes().to_vec());
        assert_eq!(parse("[]200").unwrap(), b"[]");
        assert_eq!(parse("sum\n200").unwrap(), b"sum\n");
        assert_eq!(parse("504"), Err(TIMEOUT));
        assert_eq!(parse("bad gateway502"), Err(UNAVAILABLE));
        assert_eq!(parse("429"), Err(RATE_LIMIT));
        assert_eq!(
            parse(r#"{"message":"API rate limit exceeded"}403"#),
            Err(RATE_LIMIT)
        );
        assert_ne!(parse("forbidden403"), Err(RATE_LIMIT));
        assert_eq!(response(Some(124), b"partial200".to_vec()), Err(TIMEOUT));
        assert_eq!(response(Some(18), b"partial200".to_vec()), Err(UNAVAILABLE));
        assert_eq!(parse(""), Err(INVALID_RELEASE));
    }
    #[test]
    fn sources() {
        assert!(tag("v26.12.22"));
        assert!(!tag("v1/evil"));
        assert!(!tag("v1?url"));
        let hex = "a".repeat(64);
        assert!(verify(&format!("SHA2-256= {hex}"), &hex));
        assert!(!verify(&format!("SHA1= {hex}"), &hex));
        assert!(asset("arm").is_err());
        assert!(asset("aarch64").unwrap().contains("v8a"));
    }
}

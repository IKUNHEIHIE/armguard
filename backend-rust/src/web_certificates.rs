//! Website certificate lifecycle. Private material stays out of inventory, logs,
//! command arguments, history and HTTP responses.
use crate::{
    domain_valid, failure, fs, io, json, protocol::Request, revision, trusted, Failure, Path,
    Result, Site, Value, BAD, IO,
};
use std::{
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
    process::{Command, Stdio},
};

const LIVE: &str = "/etc/letsencrypt/live";
const STATE: &str = "/etc/letsencrypt/.mintpanel";
const INVALID: Failure = (
    422,
    "证书格式或私钥不正确，请提供 PEM 证书链和匹配的未加密私钥",
);
const VERIFY: Failure = (422, "证书未通过验证，请检查有效期、全部域名和中间证书链");
const MANAGED: Failure = (409, "证书由 Certbot 或外部链接管理，不能直接覆盖");
const CHANGED: Failure = (409, "证书已变化，请刷新后重试");
const DEPLOY: Failure = (409, "证书部署失败，已还原原有文件");
const CSR: Failure = (409, "证书签名请求不存在或已改变，请重新生成 CSR");
// Public trust anchors from https://developers.cloudflare.com/ssl/origin-configuration/origin-ca/
// Used only for origin verification; never added to the host trust store.
const CF_ROOTS: &[u8] = include_bytes!("cloudflare-origin-roots.pem");

pub fn handles(action: &str) -> bool {
    matches!(
        action,
        "import" | "sign_csr" | "reuse" | "self_signed" | "csr"
    )
}

fn mkdir(p: &Path) -> Result<()> {
    if !p.exists() {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(p)
            .map_err(failure)?
    }
    if !trusted(p) || !p.is_dir() {
        return Err(IO);
    }
    Ok(())
}
fn save(p: &Path, data: &[u8]) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(p)
        .map_err(failure)?;
    file.write_all(data)
        .and_then(|_| file.sync_all())
        .map_err(failure)
}
fn read(p: &Path) -> Result<Vec<u8>> {
    let path = p.canonicalize().map_err(|_| INVALID)?;
    if !path.starts_with("/etc/letsencrypt")
        || !trusted(&path)
        || !path.is_file()
        || path.metadata().map_err(failure)?.len() > 128 * 1024
    {
        return Err(INVALID);
    }
    fs::read(path).map_err(failure)
}
fn openssl(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("/usr/bin/openssl")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .map_err(failure)?;
    if !out.status.success() {
        return Err(INVALID);
    }
    Ok(out.stdout)
}
fn make_key(dir: &Path) -> Result<()> {
    let key = openssl(
        dir,
        &[
            "genpkey",
            "-algorithm",
            "EC",
            "-pkeyopt",
            "ec_paramgen_curve:P-256",
        ],
    )?;
    save(&dir.join("privkey.pem"), &key)
}
fn names<'a>(domain: &'a str, aliases: &'a [String]) -> impl Iterator<Item = &'a str> {
    std::iter::once(domain).chain(aliases.iter().map(String::as_str))
}
fn generate(dir: &Path, domain: &str, aliases: &[String], self_signed: bool) -> Result<Vec<u8>> {
    make_key(dir)?;
    let hosts = names(domain, aliases)
        .map(|s| format!("DNS:{s}"))
        .collect::<Vec<_>>()
        .join(",");
    let cn = format!(
        "/CN={}",
        if domain.len() <= 64 {
            domain
        } else {
            "MintPanel"
        }
    );
    let san = format!("subjectAltName={hosts}");
    let mut args = vec![
        "req",
        "-new",
        "-sha256",
        "-key",
        "privkey.pem",
        "-subj",
        &cn,
        "-addext",
        &san,
    ];
    if self_signed {
        args.extend([
            "-x509",
            "-days",
            "365",
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-addext",
            "extendedKeyUsage=serverAuth",
        ])
    }
    openssl(dir, &args)
}

fn verify(dir: &Path, domain: &str, aliases: &[String], self_signed: bool) -> Result<()> {
    let chain = read(&dir.join("fullchain.pem"))?;
    let body = std::str::from_utf8(&chain).map_err(|_| INVALID)?.trim();
    let end = "-----END CERTIFICATE-----";
    if !body.starts_with("-----BEGIN CERTIFICATE-----")
        || !body.ends_with(end)
        || body.contains("PRIVATE KEY")
        || body.matches(end).count() > 10
    {
        return Err(INVALID);
    }
    for part in body.split_terminator(end) {
        let encoded = part
            .trim()
            .strip_prefix("-----BEGIN CERTIFICATE-----")
            .ok_or(INVALID)?;
        if !encoded
            .bytes()
            .all(|b| b.is_ascii_whitespace() || b.is_ascii_alphanumeric() || b"+/=".contains(&b))
        {
            return Err(INVALID);
        }
    }
    let key = openssl(
        dir,
        &["pkey", "-in", "privkey.pem", "-passin", "pass:", "-pubout"],
    )?;
    if key != openssl(dir, &["x509", "-in", "fullchain.pem", "-pubkey", "-noout"])? {
        return Err(INVALID);
    }
    // Normalise the leaf separately: openssl -checkhost must never write into cert.pem.
    save(
        &dir.join("cert.pem"),
        &openssl(dir, &["x509", "-in", "fullchain.pem"])?,
    )?;
    let mut verify = vec![
        "verify",
        "-purpose",
        "sslserver",
        "-untrusted",
        "fullchain.pem",
    ];
    if self_signed {
        verify.extend(["-trusted", "cert.pem", "-check_ss_sig"]);
    } else {
        save(&dir.join("origins.pem"), CF_ROOTS)?;
        if openssl(
            dir,
            &[
                "verify",
                "-CAfile",
                "origins.pem",
                "-no-CApath",
                "-no-CAstore",
                "-purpose",
                "sslserver",
                "cert.pem",
            ],
        )
        .is_ok()
        {
            verify.extend(["-CAfile", "origins.pem", "-no-CApath", "-no-CAstore"])
        }
    }
    for host in names(domain, aliases) {
        let mut args = verify.clone();
        args.extend(["-verify_hostname", host, "cert.pem"]);
        openssl(dir, &args).map_err(|_| VERIFY)?;
    }
    if !self_signed {
        fs::remove_file(dir.join("origins.pem")).map_err(failure)?
    }
    Ok(())
}

struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn exchange(a: &Path, b: &Path) -> Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    renameat_with(CWD, a, CWD, b, RenameFlags::EXCHANGE).map_err(|e| failure(io::Error::from(e)))
}

pub struct AcmeConfig(Stage);
impl AcmeConfig {
    pub fn new(eab: &crate::protocol::ExternalAccount) -> Result<Self> {
        mkdir(Path::new(STATE))?;
        let stage = Stage(Path::new(STATE).join(revision()?));
        mkdir(&stage.0)?;
        let config=format!("server = https://acme.zerossl.com/v2/DV90\nemail = {}\neab-kid = {}\neab-hmac-key = {}\n",eab.email,eab.kid,eab.hmac);
        save(&stage.0.join("client.ini"), config.as_bytes())?;
        Ok(Self(stage))
    }
    pub fn path(&self) -> PathBuf {
        self.0 .0.join("client.ini")
    }
}

pub fn standalone_domains() -> Result<Vec<String>> {
    let mut domains = vec![];
    if !Path::new(LIVE).exists() {
        return Ok(domains);
    }
    for entry in fs::read_dir(LIVE).map_err(failure)? {
        let entry = entry.map_err(failure)?;
        let name = entry.file_name();
        if let Some(domain) = name.to_str().filter(|s| domain_valid(s)) {
            if trusted(&entry.path().join(".mintpanel")) {
                domains.push(domain.to_owned())
            }
        }
    }
    domains.sort();
    Ok(domains)
}

pub fn install(
    req: &Request,
    site: Option<&Site>,
    activate: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    let domain = req.domain.as_str();
    let aliases = site.map_or(&[][..], |s| s.aliases.as_slice());
    let live = Path::new(LIVE).join(domain);
    if !domain_valid(domain) || !trusted(Path::new(LIVE)) {
        return Err(BAD);
    }
    if Path::new(&format!("/etc/letsencrypt/renewal/{domain}.conf")).exists()
        || live.is_symlink()
        || live.exists()
            && (!trusted(&live)
                || !live.is_dir()
                || fs::read_dir(&live).map_err(failure)?.any(|f| {
                    f.map_or(true, |f| {
                        !trusted(&f.path())
                            || !f.path().is_file()
                            || !matches!(
                                f.file_name().to_str(),
                                Some(
                                    ".mintpanel"
                                        | "cert.pem"
                                        | "chain.pem"
                                        | "fullchain.pem"
                                        | "privkey.pem"
                                )
                            )
                    })
                }))
    {
        return Err(MANAGED);
    }
    let existing = live.exists();
    let input = req.pem.as_ref();
    let standalone = input.is_some_and(|p| p.standalone);
    let marked = trusted(&live.join(".mintpanel"));
    if standalone && (site.is_some() || existing && !marked) {
        return Err(MANAGED);
    }
    let current = crate::certificate(domain);
    if existing && !current["serial"].is_string() {
        return Err(MANAGED);
    }
    if current["serial"].as_str() != input.and_then(|p| p.serial.as_deref()) {
        return Err(CHANGED);
    }
    mkdir(Path::new(STATE))?;
    let pending = Path::new(STATE).join(format!("{domain}.key"));
    let st = Stage(Path::new(STATE).join(revision()?));
    let dir = &st.0;
    mkdir(dir)?;
    match req.action.as_str() {
        "csr" => {
            let csr = generate(dir, domain, aliases, false)?;
            fs::rename(dir.join("privkey.pem"), pending).map_err(failure)?;
            return Ok(json!({"csr":String::from_utf8(csr).map_err(|_|INVALID)?}));
        }
        "self_signed" => {
            let cert = generate(dir, domain, aliases, true)?;
            save(&dir.join("fullchain.pem"), &cert)?;
        }
        "import" | "sign_csr" => {
            let data = input.ok_or(INVALID)?;
            let key = if req.action == "import" {
                data.key.as_bytes().to_vec()
            } else {
                read(&pending).map_err(|_| CSR)?
            };
            save(&dir.join("input.pem"), &key)?;
            let canonical = openssl(dir, &["pkey", "-in", "input.pem", "-passin", "pass:"])?;
            fs::remove_file(dir.join("input.pem")).map_err(failure)?;
            save(&dir.join("privkey.pem"), &canonical)?;
            save(&dir.join("fullchain.pem"), data.chain.trim().as_bytes())?;
        }
        "reuse" => {
            let source = &input.ok_or(INVALID)?.source;
            if source == domain || !domain_valid(source) {
                return Err(BAD);
            }
            for name in ["privkey.pem", "fullchain.pem"] {
                save(
                    &dir.join(name),
                    &read(&Path::new(LIVE).join(source).join(name))?,
                )?;
            }
        }
        _ => return Err(BAD),
    }
    if standalone || marked {
        save(&dir.join(".mintpanel"), b"")?
    }
    verify(dir, domain, aliases, req.action == "self_signed")?;
    if existing {
        exchange(dir, &live)?
    } else {
        fs::rename(dir, &live).map_err(failure)?
    }
    let result = activate();
    if result.is_err() {
        if existing {
            // Never allow the temporary directory guard to delete the original on rollback failure.
            if exchange(dir, &live).is_err() {
                std::mem::forget(st);
                return Err(IO);
            }
        } else {
            fs::rename(&live, dir).map_err(failure)?
        }
        if !crate::validated() || !crate::reload() {
            return Err(IO);
        }
        return result;
    }
    if existing {
        let backup = Path::new(STATE).join(format!("{domain}.previous"));
        let saved = if backup.exists() {
            exchange(dir, &backup)
        } else {
            fs::rename(dir, backup).map_err(failure)
        };
        if saved.is_err() {
            std::mem::forget(st);
            return Err(IO);
        }
    }
    if req.action == "sign_csr" {
        let _ = fs::remove_file(pending);
    }
    Ok(json!({"certificate":crate::certificate(domain)}))
}

pub fn reload() -> Result<Value> {
    if crate::validated() && crate::reload() {
        Ok(Value::Null)
    } else {
        Err(DEPLOY)
    }
}

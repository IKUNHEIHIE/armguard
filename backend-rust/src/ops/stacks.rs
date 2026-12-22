//! Fixed Compose projects. Only the broker reads the manifests and DB secrets.
use super::*;
use rand_core::{OsRng, RngCore};
use std::io::Write;

fn password() -> String {
    let mut bytes = [0u8; 24];
    OsRng.fill_bytes(&mut bytes);
    use std::fmt::Write as _;
    bytes.iter().fold(String::with_capacity(48), |mut out, x| {
        write!(out, "{x:02x}").unwrap();
        out
    })
}
fn manifest(name: &str, kind: &str, port: u16) -> Result<Value> {
    let (image, http, dir) = match kind {
        "php" => ("php:8.4-apache", 80, "/var/www/html"),
        "wordpress" => ("wordpress:php8.3-apache", 80, "/var/www/html"),
        "kuma" => ("louislam/uptime-kuma:2", 3001, "/app/data"),
        "gitea" => ("gitea/gitea:1-rootless", 3000, "/var/lib/gitea"),
        "openlist" => ("openlistteam/openlist:latest", 5244, "/opt/openlist/data"),
        _ => return Err(BAD),
    };
    let make = |image: &str| {
        json!({"image":image,"restart":"unless-stopped","mem_limit":"384m","cpus":0.75,"pids_limit":192,
      "security_opt":["no-new-privileges:true"],"labels":{(LABEL):format!("stack-{name}")},
      "logging":{"driver":"json-file","options":{"max-size":"4m","max-file":"2"}}})
    };
    let mut web = make(image);
    web["ports"] = json!([format!("127.0.0.1:{port}:{http}")]);
    web["volumes"] = json!([format!("data:{dir}")]);
    let mut doc = json!({"x-armguard":{"name":name,"kind":kind,"port":port},"services":{"web":web},"volumes":{"data":{}}});
    if kind == "php" {
        doc["services"]["web"]["command"]=json!(["sh","-ec","if [ ! -e index.php ] && [ ! -e index.html ]; then printf '%s' '<?php echo \"ArmGuard PHP \",PHP_MAJOR_VERSION,\".\",PHP_MINOR_VERSION; ?>' > index.php; fi; exec apache2-foreground"]);
    }
    if kind == "openlist" {
        doc["services"]["web"]["volumes"] =
            json!([{"type":"volume","source":"data","target":dir,"volume":{"nocopy":true}}]);
    }
    if kind == "gitea" {
        doc["volumes"]["config"] = json!({});
        doc["services"]["web"]["volumes"] = json!(["data:/var/lib/gitea", "config:/etc/gitea"]);
    }
    if kind == "wordpress" {
        let pass = password();
        let mut db = make("mariadb:11.4");
        db["environment"] = json!({"MARIADB_DATABASE":"wordpress","MARIADB_USER":"wp","MARIADB_PASSWORD":pass,"MARIADB_ROOT_PASSWORD":password()});
        db["volumes"] = json!(["database:/var/lib/mysql"]);
        db["networks"] = json!(["private"]);
        db["healthcheck"] = json!({"test":["CMD","healthcheck.sh","--connect","--innodb_initialized"],"interval":"4s","timeout":"3s","retries":24});
        doc["networks"] = json!({"private":{"internal":true},"default":{}});
        doc["volumes"]["database"] = json!({});
        doc["services"]["db"] = db;
        let web = &mut doc["services"]["web"];
        web["environment"] = json!({"WORDPRESS_DB_HOST":"db:3306","WORDPRESS_DB_USER":"wp","WORDPRESS_DB_PASSWORD":pass,"WORDPRESS_DB_NAME":"wordpress"});
        web["depends_on"] = json!({"db":{"condition":"service_healthy"}});
        web["networks"] = json!(["default", "private"]);
    }
    Ok(doc)
}
fn read(file: &Path) -> Result<Value> {
    serde_json::from_slice(&fs::read(file).map_err(|_| MISSING)?).map_err(|_| IO)
}
pub(super) fn inventory(containers: &[Value]) -> Result<Vec<Value>> {
    let mut result = vec![];
    for entry in fs::read_dir(".").map_err(|_| IO)? {
        let path = entry.map_err(|_| IO)?.path();
        let Some(name) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix("ags-"))
            .and_then(|n| n.strip_suffix(".json"))
            .filter(|n| protocol::name_valid(n))
        else {
            continue;
        };
        let Ok(doc) = read(&path) else { continue };
        let meta = &doc["x-armguard"];
        let owner = format!("stack-{name}");
        let members: Vec<_> = containers.iter().filter(|c| c["owner"] == owner).collect();
        let active = members.iter().filter(|c| c["state"] == "running").count();
        result.push(json!({"name":name,"kind":meta["kind"],"image":meta.get("release").unwrap_or(&doc["services"]["web"]["image"]),"previous":meta["previous"],"port":meta["port"],"total":if meta["kind"]=="wordpress"{2}else{1},"active":active,"present":members.len()}));
    }
    result.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(result)
}
pub(super) fn execute(req: &Request, policy: &Policy) -> Result<Value> {
    let name = req.name.as_deref().ok_or(BAD)?;
    let project = format!("ags-{name}");
    let config = format!("{project}.json");
    let file = Path::new(&config);
    let compose = |args: &[&str]| {
        let mut flags = vec!["compose", "--project-name", &project, "-f", &config];
        flags.extend_from_slice(args);
        perform(&flags, COMPOSE)
    };
    let members = |all| {
        output(&[
            "ps",
            if all { "-aq" } else { "-q" },
            "--filter",
            &format!("label=com.docker.compose.project={project}"),
        ])
    };
    if req.action == "files" {
        let doc = read(file)?;
        let meta = &doc["x-armguard"];
        if meta["kind"] != "php"
            || meta["name"] != name
            || meta["port"].as_u64() != req.port.map(u64::from)
        {
            return Err(BAD);
        }
        let volume = format!("{project}_data");
        let info = output(&[
            "volume",
            "inspect",
            "--format",
            r#"{{index .Labels "com.docker.compose.project"}} {{.Mountpoint}}"#,
            &volume,
        ])?;
        let path = format!("/var/lib/docker/volumes/{volume}/_data");
        if info != format!("{project} {path}") {
            return Err((409, "请检查 PHP 项目数据卷和 Docker 数据目录"));
        }
        return Ok(json!({"path":path}));
    }
    if req.action == "restore" {
        return restore(req, policy);
    }
    if req.action == "install" {
        let mut doc = manifest(
            name,
            req.target.as_deref().ok_or(BAD)?,
            req.port.ok_or(BAD)?,
        )?;
        if let Some(version) = req.version.as_deref() {
            let image = select(req.target.as_deref().ok_or(BAD)?, version)?;
            doc["services"]["web"]["image"] = json!(image);
        }
        authorized(&doc, policy)?;
        if file.exists()
            || !members(true)?.is_empty()
            || !output(&[
                "volume",
                "ls",
                "-q",
                "--filter",
                &format!("label=com.docker.compose.project={project}"),
            ])?
            .is_empty()
        {
            return Err(EXISTS);
        }
        let tmp = format!("{config}.tmp");
        let mut f = fs::File::create(&tmp).map_err(|_| IO)?;
        f.write_all(doc.to_string().as_bytes())
            .and_then(|_| f.sync_all())
            .and_then(|_| fs::rename(&tmp, file))
            .map_err(|_| IO)?;
        if req.target.as_deref() == Some("openlist") {
            // Initialize only the named volume root. The long-running server stays unprivileged.
            compose(&[
                "run",
                "--rm",
                "--no-deps",
                "--user",
                "0:0",
                "--entrypoint",
                "chown",
                "web",
                "1001:1001",
                "/opt/openlist/data",
            ])?;
        }
        // Keep the manifest for retry even on image pull failures. Never lose volume credentials.
        compose(&[
            "up",
            "-d",
            "--pull",
            "missing",
            "--wait",
            "--wait-timeout",
            "110",
        ])
        .map_err(|_| (409, "部署未完成，请检查端口和镜像，刷新后可重新启动或清理"))?;
    } else {
        let mut doc = read(file)?;
        match req.action.as_str() {
            "backup" if members(false)?.is_empty() && !members(true)?.is_empty() => {
                return backup(name, &doc)
            }
            "backup" => return Err((409, "备份前请停止项目，保留容器")),
            "upgrade" | "rollback" => {
                authorized(&doc, policy)?;
                let web = output(&["compose", "-p", &project, "-f", &config, "ps", "-q", "web"])?;
                if web.is_empty() {
                    return Err((409, "请先启动应用"));
                }
                let image_id = output(&["inspect", "--format", "{{.Image}}", &web])?;
                let current = doc["services"]["web"]["image"]
                    .as_str()
                    .ok_or(IO)?
                    .to_string();
                let kind = doc["x-armguard"]["kind"].as_str().ok_or(IO)?;
                let old = doc.clone();
                let (next, label) = if req.action == "rollback" {
                    let prev = doc["x-armguard"]["previous"]
                        .as_str()
                        .ok_or((409, "没有可回退版本"))?;
                    let tag = doc["x-armguard"]["previous_tag"].as_str().ok_or(IO)?;
                    output(&["image", "inspect", "--format", "{{.Id}}", tag])
                        .map_err(|_| (409, "本地回退镜像已移除"))?;
                    (tag.to_owned(), prev.to_owned())
                } else {
                    let source = manifest(name, kind, req.port.unwrap_or(8080))?;
                    let image = match req.version.as_deref() {
                        Some(version) => select(kind, version)?,
                        None => source["services"]["web"]["image"].as_str().ok_or(IO)?,
                    };
                    perform(&["pull", image], (502, "镜像拉取失败，当前项目未修改"))?;
                    (image.to_string(), image.to_string())
                };
                let tag = format!(
                    "armguard-local/{name}:{}",
                    image_id.strip_prefix("sha256:").ok_or(IO)?
                );
                perform(&["tag", &image_id, &tag], COMPOSE)?;
                doc["x-armguard"]["previous"] = old["x-armguard"]
                    .get("release")
                    .cloned()
                    .unwrap_or(json!(current));
                doc["x-armguard"]["previous_tag"] = json!(tag.clone());
                doc["x-armguard"]["release"] = json!(label);
                doc["services"]["web"]["image"] = json!(next);
                write_config(file, &doc)?;
                if compose(&[
                    "up",
                    "-d",
                    "--pull",
                    "never",
                    "--wait",
                    "--wait-timeout",
                    "70",
                    "web",
                ])
                .is_err()
                {
                    let mut prior = old;
                    prior["services"]["web"]["image"] = json!(tag);
                    write_config(file, &prior)?;
                    compose(&["up", "-d", "--pull", "never", "web"])?;
                    return Err((409, "启动失败，已尝试切回原镜像，请检查状态"));
                }
            }
            "start" => {
                authorized(&doc, policy)?;
                compose(&["up", "-d", "--pull", "missing"])?
            }
            "stop" => compose(&["stop", "-t", "10"])?,
            "remove" if members(false)?.is_empty() => compose(&["down", "-t", "10"])?,
            "purge" if members(true)?.is_empty() => {
                compose(&["down", "--volumes"])?;
                fs::remove_file(file).map_err(|_| IO)?;
            }
            _ => return Err(BAD),
        }
    }
    Ok(Value::Null)
}
fn authorized(doc: &Value, policy: &Policy) -> Result<()> {
    let meta = &doc["x-armguard"];
    let port = meta["port"]
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .ok_or(BAD)?;
    if !policy.stacks.iter().any(|s| meta["kind"] == *s)
        || !policy.ports.contains(&port)
        || port < 1024
        || (18089..=18091).contains(&port)
    {
        return Err(BAD);
    }
    Ok(())
}
fn select(kind: &str, v: &str) -> Result<&'static str> {
    match (kind, v) {
        ("php", "8.3") => Ok("php:8.3-apache"),
        ("php", "8.4") => Ok("php:8.4-apache"),
        ("gitea", "1.25") => Ok("gitea/gitea:1.25-rootless"),
        ("gitea", "stable") => Ok("gitea/gitea:1-rootless"),
        _ => Err(BAD),
    }
}
fn write_config(path: &Path, doc: &Value) -> Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, doc.to_string())
        .and_then(|_| fs::rename(tmp, path))
        .map_err(|_| IO)
}
fn hash(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut sha = Sha256::new();
    io::copy(&mut fs::File::open(path).map_err(|_| IO)?, &mut sha).map_err(|_| IO)?;
    Ok(format!("{:x}", sha.finalize()))
}
const STORE: &str = "stack-backups";
const COPY: Failure = (
    409,
    "卷备份或还原失败，请检查 nginx:alpine 工具镜像与磁盘空间",
);
fn parts(doc: &Value) -> Result<Vec<&str>> {
    let mut names = vec![];
    for key in doc["volumes"].as_object().ok_or(IO)?.keys() {
        if !matches!(key.as_str(), "data" | "config" | "database") {
            return Err(BAD);
        }
        names.push(key.as_str())
    }
    Ok(names)
}
fn transfer(volume: &str, path: &Path, save: bool) -> Result<()> {
    let mode = if save { "ro" } else { "rw" };
    output(&["volume", "inspect", "--format", "{{.Name}}", volume]).map_err(|_| COPY)?;
    let mut cmd = cli();
    cmd.args([
        "run",
        "--rm",
        "-i",
        "--network",
        "none",
        "--read-only",
        "--security-opt",
        "no-new-privileges",
        "--memory",
        "96m",
        "--pids-limit",
        "32",
        "-v",
        &format!("{volume}:/data:{mode}"),
        "--entrypoint",
        "tar",
        "nginx:alpine",
        "-C",
        "/data",
    ]);
    cmd.stderr(Stdio::null());
    if save {
        cmd.args(["-czf", "-", "."])
            .stdout(fs::File::create_new(path).map_err(|_| IO)?);
    } else {
        cmd.args(["-xzf", "-"])
            .stdin(fs::File::open(path).map_err(|_| IO)?)
            .stdout(Stdio::null());
    }
    if !cmd.status().map_err(|_| COPY)?.success() {
        return Err(COPY);
    }
    Ok(())
}
fn backup(name: &str, doc: &Value) -> Result<Value> {
    let id = format!("{}{}", &password()[..32], &password()[..32]);
    let dir = Path::new(STORE).join(&id);
    fs::create_dir_all(&dir).map_err(|_| IO)?;
    let result = (|| {
        let mut checks = json!({});
        let mut size = 0;
        for part in parts(doc)? {
            let archive = dir.join(part);
            transfer(&format!("ags-{name}_{part}"), &archive, true)?;
            checks[part] = json!(hash(&archive)?);
            size += archive.metadata().map_err(|_| IO)?.len();
        }
        let summary = json!({"name":name,"id":id,"kind":doc["x-armguard"]["kind"],"size":size,"created_at":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()});
        let data = json!({"summary":summary,"checks":checks,"doc":doc});
        write_config(&dir.join("bundle.json"), &data)?;
        Ok(summary)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(dir);
    }
    result
}
pub(super) fn copies() -> Result<Vec<Value>> {
    let mut rows = vec![];
    if Path::new(STORE).exists() {
        for item in fs::read_dir(STORE).map_err(|_| IO)? {
            let path = item.map_err(|_| IO)?.path();
            if let Ok(doc) = read(&path.join("bundle.json")) {
                rows.push(doc["summary"].clone())
            }
        }
    }
    Ok(rows)
}
fn restore(req: &Request, policy: &Policy) -> Result<Value> {
    let name = req.target.as_deref().ok_or(BAD)?;
    let project = format!("ags-{name}");
    let config = format!("{project}.json");
    let dir = Path::new(STORE).join(req.id.as_deref().ok_or(BAD)?);
    let bundle = read(&dir.join("bundle.json"))?;
    if bundle["summary"]["name"] != req.name.as_deref().ok_or(BAD)? {
        return Err(MISSING);
    }
    let mut doc = bundle["doc"].clone();
    let port = req.port.ok_or(BAD)?;
    let kind = doc["x-armguard"]["kind"].as_str().ok_or(IO)?;
    doc["services"]["web"]["ports"] =
        manifest(name, kind, port)?["services"]["web"]["ports"].clone();
    doc["x-armguard"]["name"] = json!(name);
    doc["x-armguard"]["port"] = json!(port);
    for service in doc["services"].as_object_mut().ok_or(IO)?.values_mut() {
        service["labels"][LABEL] = json!(format!("stack-{name}"));
    }
    authorized(&doc, policy)?;
    if Path::new(&config).exists()
        || !output(&[
            "ps",
            "-aq",
            "--filter",
            &format!("label=com.docker.compose.project={project}"),
        ])?
        .is_empty()
    {
        return Err(EXISTS);
    }
    let volumes = output(&["volume", "ls", "-q"])?;
    let parts = parts(&doc)?;
    for part in &parts {
        if volumes.lines().any(|v| v == format!("{project}_{part}")) {
            return Err(EXISTS);
        }
        if bundle["checks"][part] != hash(&dir.join(part))? {
            return Err((409, "卷校验失败"));
        }
    }
    write_config(Path::new(&config), &doc)?;
    let restore_all = || {
        perform(
            &[
                "compose", "-p", &project, "-f", &config, "create", "--pull", "missing",
            ],
            COMPOSE,
        )?;
        for part in &parts {
            transfer(&format!("{project}_{part}"), &dir.join(part), false)?
        }
        perform(
            &[
                "compose",
                "-p",
                &project,
                "-f",
                &config,
                "up",
                "-d",
                "--pull",
                "never",
                "--wait",
                "--wait-timeout",
                "100",
            ],
            COMPOSE,
        )
    };
    if let Err(err) = restore_all() {
        if perform(
            &[
                "compose",
                "-p",
                &project,
                "-f",
                &config,
                "down",
                "--volumes",
            ],
            COMPOSE,
        )
        .is_ok()
        {
            let _ = fs::remove_file(&config);
        }
        return Err(err);
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_web_is_published() {
        let doc = manifest("demo", "wordpress", 8081).unwrap();
        assert_eq!(doc["services"]["web"]["ports"][0], "127.0.0.1:8081:80");
        assert!(doc["services"]["db"]["ports"].is_null());
        assert_eq!(doc["networks"]["private"]["internal"], true);
        assert!(manifest("demo", "unknown", 8081).is_err());
    }
}

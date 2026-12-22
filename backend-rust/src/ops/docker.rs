use super::*;
#[path = "recreate.rs"]
mod recreate;
#[path = "compose.rs"]
mod spec;
mod stacks;
use serde::Deserialize;
use std::path::Path;
const FAILED: Failure = (409, "容器操作失败，请检查资源状态、镜像和端口占用");
const COMPOSE: Failure = (409, "Compose 操作失败，请核对项目状态与镜像");
const LABEL: &str = "org.armguard.owner";
#[derive(Deserialize)]
struct Policy {
    images: Vec<String>,
    ports: Vec<u16>,
    #[serde(default)]
    stacks: Vec<String>,
}

fn approved<'a>(policy: &Policy, image: Option<&'a String>) -> Result<&'a str> {
    image
        .filter(|i| policy.images.contains(i))
        .map(String::as_str)
        .ok_or(BAD)
}
fn inventory(policy: &Policy) -> Result<Value> {
    let raw = output(&[
        "ps",
        "-a",
        "--no-trunc",
        "--format",
        r#"{"id":{{json .ID}},"name":{{json .Names}},"image":{{json .Image}},"state":{{json .State}},"status":{{json .Status}},"ports":{{json .Ports}},"networks":{{json .Networks}},"previous":{{json (.Label "org.armguard.previous")}},"app":{{json (.Label "org.armguard.app")}},"owner":{{json (.Label "org.armguard.owner")}}}"#,
    ])?;
    let containers = raw
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| ENGINE)?;
    let mut images = vec![];
    let rows = output(&[
        "image",
        "ls",
        "--format",
        "{{.Repository}}:{{.Tag}} {{.Size}}",
    ])?;
    for row in rows.lines() {
        if let Some((image, size)) = row.split_once(' ') {
            if protocol::image_valid(image) {
                images.push(json!({"image":image,"size":size}));
            }
        }
    }
    for image in &policy.images {
        if !images.iter().any(|v| v["image"] == *image) {
            images.push(json!({"image":image,"size":null}));
        }
    }
    let mut projects = vec![];
    for file in fs::read_dir(".").map_err(|_| IO)? {
        let name = file.map_err(|_| IO)?.file_name();
        if let Some(project) = name
            .to_str()
            .and_then(|s| s.strip_prefix("agp-"))
            .and_then(|s| s.strip_suffix(".json"))
            .filter(|s| protocol::name_valid(s))
        {
            projects.push(project.to_string());
        }
    }
    projects.sort();
    let stacks = stacks::inventory(&containers)?;
    Ok(
        json!({"copies":stacks::copies()?,"stacks":stacks,"approved":policy.images,"templates":policy.stacks,"containers":containers,"images":images,"projects":projects,"ports":policy.ports,"volumes":volumes()?,"networks":networks()?}),
    )
}
fn service(image: &str, name: &str) -> Value {
    json!({"image":image,"pull_policy":"never","network_mode":"none","mem_limit":"96m","pids_limit":64,
        "security_opt":["no-new-privileges:true"],"cpus":0.5,
        "logging":{"driver":"json-file","options":{"max-size":"4m","max-file":"2"}},
        "labels":{(LABEL):format!("compose-{name}")}})
}
fn project(req: &Request, policy: &Policy) -> Result<Value> {
    let name = req.name.as_deref().ok_or(BAD)?;
    let project = format!("agp-{name}");
    let config = format!("{project}.json");
    let compose = |args: &[&str]| {
        let mut flags = vec![
            "compose",
            "--project-name",
            project.as_str(),
            "-f",
            config.as_str(),
        ];
        flags.extend_from_slice(args);
        perform(&flags, COMPOSE)
    };
    if req.action == "create" {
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
        let config_json = if let Some(input) = &req.compose {
            spec::normalize(input, name)?
        } else {
            let mut services =
                json!({"primary":service(approved(policy,req.image.as_ref())?,name)});
            if req.secondary.is_some() {
                services["secondary"] = service(approved(policy, req.secondary.as_ref())?, name);
            }
            json!({"services":services})
        };
        spec::store(&config, &config_json)?;
        if let Err(err) = compose(&["up", "-d", "--pull", "missing"]) {
            if compose(&["down"]).is_ok() {
                let _ = fs::remove_file(config);
            }
            return Err(err);
        }
    } else {
        if !Path::new(&config).is_file() {
            return Err(MISSING);
        }
        match req.action.as_str() {
            "read" => return spec::read(&config),
            "update" => {
                let old = fs::read(&config).map_err(|_| IO)?;
                let expected = format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(&old));
                if req.id.as_deref() != Some(&expected) {
                    return Err((409, "编排已更改，请重新打开"));
                }
                let next = spec::normalize(req.compose.as_ref().ok_or(BAD)?, name)?;
                spec::store(&config, &next)?;
                if let Err(e) = compose(&["up", "-d", "--pull", "missing", "--remove-orphans"]) {
                    fs::write(&config, old).map_err(|_| IO)?;
                    compose(&["up", "-d", "--pull", "never", "--remove-orphans"])
                        .map_err(|_| (500, "配置已还原，原项目启动失败，请检查容器"))?;
                    return Err(e);
                }
            }
            "start" => compose(&["start"])?,
            "stop" => compose(&["stop", "-t", "8"])?,
            "remove" => {
                compose(&["down", "-t", "8"])?;
                fs::remove_file(config).map_err(|_| IO)?;
            }
            _ => return Err(BAD),
        }
    }
    Ok(Value::Null)
}
fn create(req: &Request, policy: &Policy) -> Result<Value> {
    launch(req, policy, None)
}
fn launch(req: &Request, policy: &Policy, previous: Option<(&str, &str)>) -> Result<Value> {
    let name = format!("agc-{}", req.name.as_deref().ok_or(BAD)?);
    let app = req.engine == "app";
    let image = if app {
        approved(policy, req.image.as_ref())?
    } else {
        req.image.as_deref().ok_or(BAD)?
    };
    let mem = req.memory.unwrap_or(128);
    let cpu = req.cpu.unwrap_or(50);
    if !(32..=32768).contains(&mem) || !(5..=6400).contains(&cpu) {
        return Err(BAD);
    }
    let memory = format!("--memory={mem}m");
    let cpus = format!("--cpus={:.2}", cpu as f64 / 100.0);
    let mut args = vec![
        "create",
        "--pull=missing",
        "--name",
        &name,
        "--label",
        "org.armguard.owner=standalone",
        &memory,
        &cpus,
        "--pids-limit=64",
        "--security-opt=no-new-privileges",
        "--log-opt=max-size=4m",
        "--log-opt=max-file=2",
    ];
    let keys = environment(req.env.as_deref().unwrap_or(""))?
        .into_iter()
        .map(|(k, _)| k)
        .collect::<Vec<_>>()
        .join(",");
    let overrides = format!("org.armguard.overrides={keys}");
    args.extend(["--label", &overrides]);
    let prior;
    let restart_label;
    if let Some((old, restart)) = previous {
        prior = format!("org.armguard.previous={old}");
        restart_label = format!("org.armguard.previous_restart={restart}");
        args.extend(["--label", &prior, "--label", &restart_label]);
    }
    let app_label;
    if req.engine == "app" {
        app_label = format!("org.armguard.app={}", req.volume.as_deref().ok_or(BAD)?);
        args.extend(["--label", &app_label, "--restart=unless-stopped"]);
    }
    if !app {
        let restart = req.restart.as_deref().unwrap_or("unless-stopped");
        if !spec::restart(restart) {
            return Err(BAD);
        }
        args.extend(["--restart", restart]);
    }
    let port;
    let network;
    if let Some(n) = req.port {
        let dst = req.container_port.unwrap_or(80);
        spec::port(n, dst)?;
        let ip = if req.publish_all == Some(true) {
            "0.0.0.0"
        } else {
            "127.0.0.1"
        };
        port = format!("{ip}:{n}:{dst}");
        args.extend(["--publish", &port]);
    } else if let Some(selected) = &req.network {
        network = network_id(selected)?;
        args.extend(["--network", &network]);
    } else if app {
        args.push("--network=none");
    }
    let mount;
    if req.mount.is_some() || req.volume.is_some() {
        let target = req
            .destination
            .as_deref()
            .unwrap_or(if image == "redis:7-alpine" {
                "/data"
            } else {
                "/usr/share/nginx/html"
            });
        spec::destination(target)?;
        let source = match (&req.volume, &req.mount) {
            (Some(v), None) if volumes()?.contains(v) => format!("type=volume,source=agv-{v}"),
            (None, Some(p)) => {
                spec::host(p)?;
                format!("type=bind,source={p}")
            }
            _ => return Err(BAD),
        };
        mount = format!(
            "{source},target={target}{}",
            if req.readonly == Some(true) {
                ",readonly"
            } else {
                ""
            }
        );
        args.extend(["--mount", &mount]);
    }
    let mut cmd = cli();
    // Keep values out of process arguments and the Docker CLI environment.
    let env = req.env.as_deref().unwrap_or("");
    environment(env)?;
    if !env.is_empty() {
        args.extend(["--env-file", "/dev/stdin"]);
        cmd.stdin(Stdio::piped());
    }
    args.push(image);
    let mut child = cmd
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ENGINE)?;
    if let Some(mut input) = child.stdin.take() {
        use std::io::Write;
        if input.write_all(env.as_bytes()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(FAILED);
        }
    }
    let result = child.wait_with_output().map_err(|_| ENGINE)?;
    if !result.status.success() {
        return Err(FAILED);
    }
    let id = String::from_utf8_lossy(&result.stdout).trim().to_owned();
    if req.database_network == Some(true)
        && perform(&["network", "connect", "ag-db-private", &id], FAILED).is_err()
    {
        let _ = perform(&["rm", "-v", &id], FAILED);
        return Err((409, "无法加入数据库网络，请先在应用商店安装数据库引擎"));
    }
    if let Err(e) = perform(&["start", &id], FAILED) {
        let _ = perform(&["rm", "-v", &id], FAILED);
        return Err(e);
    }
    Ok(json!({"id":id}))
}
fn owner(id: &str) -> Result<String> {
    let owner = output(&[
        "container",
        "inspect",
        "--format",
        r#"{{.Id}} {{index .Config.Labels "org.armguard.owner"}}"#,
        id,
    ])
    .map_err(|_| MISSING)?;
    let owner = owner.strip_prefix(&format!("{id} ")).ok_or(MISSING)?;
    Ok(owner.to_owned())
}
// One broker process per PTY. On EOF close the shell and reap the Docker client.
pub fn shell(id: &str, input: &mut impl Read) -> Result<()> {
    use portable_pty::{native_pty_system, CommandBuilder, PtySize};
    use std::io::Write;
    if owner(id)? != "standalone" {
        return Err(BAD);
    }
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            ..Default::default()
        })
        .map_err(|_| IO)?;
    let mut reader = pair.master.try_clone_reader().map_err(|_| IO)?;
    let mut writer = pair.master.take_writer().map_err(|_| IO)?;
    let mut cmd = CommandBuilder::new("/usr/bin/docker");
    cmd.args(["exec", "-it", "-e", "TERM=xterm-256color", id, "/bin/sh"]);
    let mut child = pair.slave.spawn_command(cmd).map_err(|_| ENGINE)?;
    drop(pair.slave);
    std::thread::spawn(move || {
        let mut out = io::stdout().lock();
        let mut buf = [0; 8192];
        if out.write_all(&[1]).and_then(|_| out.flush()).is_ok() {
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || out.write_all(&buf[..n]).and_then(|_| out.flush()).is_err() {
                    break;
                }
            }
        }
        // PTY closed while stdin may be blocked. systemd owns this one-shot cgroup.
        std::process::exit(0)
    });
    let mut header = [0; 4];
    let mut data = [0; 65536];
    while input.read_exact(&mut header).is_ok() {
        let n = u32::from_be_bytes(header) as usize;
        if n == 0 {
            if input.read_exact(&mut header).is_err() {
                break;
            }
            let [a, b, c, d] = header;
            if pair
                .master
                .resize(PtySize {
                    rows: u16::from_be_bytes([a, b]).clamp(2, 150),
                    cols: u16::from_be_bytes([c, d]).clamp(2, 400),
                    ..Default::default()
                })
                .is_err()
            {
                break;
            }
        } else if n > data.len()
            || input.read_exact(&mut data[..n]).is_err()
            || writer.write_all(&data[..n]).is_err()
        {
            break;
        }
    }
    let _ = writer.write_all(b"\x03\x04");
    let _ = child.kill();
    let _ = child.wait();
    Ok(())
}
// Drain both streams to EOF, keeping the latest bytes instead of closing
// the pipes on the first long line and losing the actual error.
fn log_tail(mut source: impl Read) -> Result<(String, bool)> {
    const LIMIT: usize = 32768;
    let mut data = Vec::with_capacity(LIMIT);
    let mut block = [0; 8192];
    let mut cut = false;
    loop {
        let n = source.read(&mut block).map_err(|_| ENGINE)?;
        if n == 0 {
            break;
        }
        if data.len() + n > LIMIT {
            data.drain(..data.len() + n - LIMIT);
            cut = true
        }
        data.extend_from_slice(&block[..n]);
    }
    Ok((String::from_utf8_lossy(&data).into_owned(), cut))
}
fn container(req: &Request) -> Result<Value> {
    let id = req.id.as_deref().ok_or(BAD)?;
    let owner = owner(id)?;
    let standalone = owner == "standalone";
    if req.action == "logs" && (standalone || owner.starts_with("compose-")) {
        let mut child = cli()
            .args(["logs", "--tail", "80", "--timestamps", id])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| ENGINE)?;
        let stderr = child.stderr.take().ok_or(ENGINE)?;
        let stdout = child.stdout.take().ok_or(ENGINE)?;
        let errors = std::thread::spawn(move || log_tail(stderr));
        let (logs, cut) = log_tail(stdout)?;
        let (extra, err_cut) = errors.join().map_err(|_| ENGINE)??;
        if !child.wait().map_err(|_| ENGINE)?.success() {
            return Err((409, "容器日志不可用，请刷新容器列表并检查日志驱动"));
        }
        return Ok(json!({"logs":format!("{logs}{extra}"),"truncated":cut||err_cut}));
    }
    if !standalone {
        return Err((403, "仅允许操作面板创建的独立容器"));
    }
    match req.action.as_str() {
        "start" => perform(&["start", id], FAILED)?,
        "stop" => perform(&["stop", "-t", "8", id], FAILED)?,
        "restart" => perform(&["restart", "-t", "8", id], FAILED)?,
        "remove" => perform(&["rm", "-v", id], (409, "请先停止容器"))?,
        _ => return Err(BAD),
    }
    Ok(Value::Null)
}
pub fn execute(req: &Request) -> Result<Value> {
    let policy: Policy = serde_json::from_slice(
        &fs::read(
            std::env::var_os("ARMGUARD_OPS_POLICY")
                .unwrap_or_else(|| "/etc/armguard-ops.json".into()),
        )
        .map_err(|_| IO)?,
    )
    .map_err(|_| IO)?;
    match (req.engine.as_str(), req.action.as_str()) {
        ("stack", _) => stacks::execute(req, &policy),
        ("app", "install") => install(req, &policy),
        ("network", _) => network(req),
        ("volume", _) => volume(req),
        ("docker", "stats") => {
            let records = output(&["stats", "--no-stream", "--format", "{{json .}}"])?;
            let stats = records
                .lines()
                .map(serde_json::from_str::<Value>)
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|_| ENGINE)?;
            Ok(json!({"stats":stats}))
        }
        ("docker", "list") => inventory(&policy),
        ("docker", "create") => create(req, &policy),
        ("docker", "revert") => recreate::revert(req.id.as_deref().ok_or(BAD)?),
        ("docker", "settings" | "recreate") => recreate::handle(req, &policy),
        ("docker", _) => container(req),
        ("compose", _) => project(req, &policy),
        ("image", action) => {
            let image = req.image.as_deref().ok_or(BAD)?;
            if action == "pull" {
                perform(&["pull", image], (502, "拉取失败，请检查镜像仓库和网络"))?
            } else {
                perform(
                    &["image", "rm", image],
                    (409, "移除失败，请检查是否仍有容器使用该镜像"),
                )?
            }
            Ok(Value::Null)
        }
        _ => Err(BAD),
    }
}

fn environment(input: &str) -> Result<Vec<(&str, &str)>> {
    let mut vars = Vec::new();
    let invalid = (400, "请逐行填写 NAME=value，最多 64 项，变量名不可重复");
    for line in input.lines().filter(|s| !s.is_empty()) {
        let (key, value) = line.split_once('=').ok_or(invalid)?;
        if vars.len() >= 64
            || key.len() > 48
            || !key
                .as_bytes()
                .first()
                .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
            || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || value.chars().any(char::is_control)
            || vars.iter().any(|(k, _)| *k == key)
        {
            return Err(invalid);
        }
        vars.push((key, value));
    }
    Ok(vars)
}
fn networks() -> Result<Vec<String>> {
    let out = output(&[
        "network",
        "ls",
        "--filter",
        "driver=bridge",
        "--filter",
        "label=org.armguard.owner=network",
        "--format",
        "{{.Name}}",
    ])?;
    Ok(out
        .lines()
        .filter_map(|v| v.strip_prefix("agn-"))
        .filter(|n| protocol::name_valid(n))
        .map(str::to_string)
        .collect())
}
fn network_id(name: &str) -> Result<String> {
    let full = format!("agn-{name}");
    let info = output(&[
        "network",
        "inspect",
        "--format",
        r#"{{.Name}} {{.Driver}} {{.Internal}} {{index .Labels "org.armguard.owner"}} {{.Id}}"#,
        &full,
    ])
    .map_err(|_| MISSING)?;
    let id = info
        .strip_prefix(&format!("{full} bridge true network "))
        .filter(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(MISSING)?;
    Ok(id.to_string())
}
fn network(req: &Request) -> Result<Value> {
    let name = req.name.as_deref().ok_or(BAD)?;
    if req.action == "create" {
        perform(
            &[
                "network",
                "create",
                "--driver",
                "bridge",
                "--internal",
                "--label",
                "org.armguard.owner=network",
                &format!("agn-{name}"),
            ],
            (409, "无法创建网络，请核对名称及可用网段"),
        )?;
    } else {
        let id = network_id(name)?;
        let used = output(&["ps", "-a", "--filter", &format!("network={id}"), "-q"])?;
        if !used.is_empty() {
            return Err((409, "请先移除引用该网络的容器"));
        }
        perform(&["network", "rm", &id], (409, "网络正在使用或已变更"))?;
    }
    Ok(Value::Null)
}

fn volumes() -> Result<Vec<String>> {
    let list = output(&[
        "volume",
        "ls",
        "--filter",
        "label=org.armguard.owner=volume",
        "--format",
        "{{.Name}}",
    ])?;
    Ok(list
        .lines()
        .filter_map(|s| s.strip_prefix("agv-"))
        .filter(|s| protocol::name_valid(s))
        .map(str::to_owned)
        .collect())
}
fn volume(req: &Request) -> Result<Value> {
    let logical = req.name.as_deref().ok_or(BAD)?;
    let name = format!("agv-{logical}");
    if req.action == "create" {
        if output(&["volume", "ls", "-q"])?.lines().any(|v| v == name) {
            return Err(EXISTS);
        }
        perform(
            &[
                "volume",
                "create",
                "--label",
                "org.armguard.owner=volume",
                &name,
            ],
            FAILED,
        )?;
    } else {
        if !volumes()?.iter().any(|v| v == logical) {
            return Err(MISSING);
        }
        perform(
            &["volume", "rm", &name],
            (409, "移除失败，请确认没有容器引用该卷"),
        )?;
    }
    Ok(Value::Null)
}
fn install(req: &Request, policy: &Policy) -> Result<Value> {
    let image = approved(policy, req.image.as_ref())?;
    let name = req.name.as_deref().ok_or(BAD)?;
    if let Some(port) = req.port {
        if image != "nginx:alpine"
            || !policy.ports.contains(&port)
            || port < 1024
            || (18089..=18091).contains(&port)
        {
            return Err(BAD);
        }
    }
    if output(&[
        "container",
        "inspect",
        "--format",
        "{{.Id}}",
        &format!("agc-{name}"),
    ])
    .is_ok()
    {
        return Err(EXISTS);
    }
    if output(&["image", "inspect", "--format", "{{.Id}}", image]).is_err() {
        perform(&["pull", image], (502, "无法下载应用镜像"))?;
    }
    let fresh = req.volume.is_none();
    let data = format!(
        "{}_{name}",
        if image == "nginx:alpine" {
            "nginx"
        } else {
            "redis"
        }
    );
    if !fresh
        && (req.volume.as_ref() != Some(&data)
            || !output(&["ps", "-aq", "--filter", &format!("volume=agv-{data}")])?.is_empty())
    {
        return Err((409, "只能复用同名且未挂载的应用卷"));
    }
    let mut disk = Request {
        engine: "volume".into(),
        action: "create".into(),
        name: Some(data.clone()),
        ..Default::default()
    };
    if fresh {
        volume(&disk)?;
    }
    let installed = create(
        &Request {
            engine: "app".into(),
            name: req.name.clone(),
            image: req.image.clone(),
            memory: req.memory,
            volume: Some(data),
            port: req.port,
            ..Default::default()
        },
        policy,
    );
    if installed.is_err() && fresh {
        disk.action = "remove".into();
        volume(&disk).map_err(|_| (409, "安装失败，请在 Docker 中核对新数据卷"))?;
    }
    installed
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_log_keeps_latest_message() {
        let (logs, cut) = log_tail(std::io::Cursor::new("x".repeat(50000) + "last error")).unwrap();
        assert!(cut && logs.len() == 32768 && logs.ends_with("last error"));
    }
    #[test]
    fn allowed_variables() {
        assert_eq!(environment("APP_MODE=dev\nTZ=UTC").unwrap().len(), 2);
        for s in ["1BAD=value", "APP_TEST", "APP_A=a\nAPP_A=b", "=x", "TZ=x\0"] {
            assert!(environment(s).is_err())
        }
    }
}

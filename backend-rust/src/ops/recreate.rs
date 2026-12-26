//! Inspect, update in-place, recreate, or revert any non-Compose Docker container.
use super::*;
use crate::protocol::{MountSpec, PortSpec};
use std::collections::BTreeSet;

const UNSUPPORTED: Failure = (
    409,
    "该容器包含暂不支持的挂载或网络模式，请保留原容器或新建容器",
);

struct ContainerSpec {
    name: String,
    image: String,
    state: String,
    memory: u16,
    cpu: u16,
    restart: String,
    env: String,
    ports: Vec<PortSpec>,
    mounts: Vec<MountSpec>,
    network_mode: String,
    networks: Vec<String>,
}

fn parse_ports(h: &Value) -> Result<Vec<PortSpec>> {
    let mut out = Vec::new();
    let Some(bindings) = h["PortBindings"].as_object() else {
        return Ok(out);
    };
    for (dst, arr) in bindings {
        let (container_str, proto) = dst.split_once('/').unwrap_or((dst.as_str(), "tcp"));
        if !matches!(proto, "tcp" | "udp") {
            return Err(UNSUPPORTED);
        }
        let container: u16 = container_str.parse().map_err(|_| UNSUPPORTED)?;
        for entry in arr.as_array().into_iter().flatten() {
            let ip = match entry["HostIp"].as_str() {
                None | Some("" | "0.0.0.0") => "0.0.0.0",
                Some("127.0.0.1") => "127.0.0.1",
                _ => return Err(UNSUPPORTED),
            };
            let host: u16 = entry["HostPort"]
                .as_str()
                .and_then(|s| s.parse().ok())
                .ok_or(UNSUPPORTED)?;
            out.push(PortSpec {
                ip: ip.to_owned(),
                host,
                container,
                proto: proto.to_owned(),
            });
        }
    }
    out.sort_by(|a, b| (a.host, &a.proto, a.container).cmp(&(b.host, &b.proto, b.container)));
    Ok(out)
}

fn parse_mounts(info: &Value) -> Result<Vec<MountSpec>> {
    let mut out = Vec::new();
    for mount in info["Mounts"].as_array().into_iter().flatten() {
        let dest = mount["Destination"].as_str().ok_or(UNSUPPORTED)?.to_owned();
        let readonly = mount["RW"] == false;
        match mount["Type"].as_str() {
            Some("bind") => out.push(MountSpec {
                kind: "bind".into(),
                source: mount["Source"].as_str().ok_or(UNSUPPORTED)?.to_owned(),
                destination: dest,
                readonly,
            }),
            Some("volume") => out.push(MountSpec {
                kind: "volume".into(),
                source: mount["Name"].as_str().ok_or(UNSUPPORTED)?.to_owned(),
                destination: dest,
                readonly,
            }),
            _ => return Err(UNSUPPORTED),
        }
    }
    Ok(out)
}

fn inspect_spec(id: &str, info: &Value) -> Result<ContainerSpec> {
    if info["Id"] != id {
        return Err(MISSING);
    }
    let c = &info["Config"];
    let h = &info["HostConfig"];
    let name = info["Name"]
        .as_str()
        .and_then(|s| s.strip_prefix('/'))
        .filter(|s| protocol::container_name_valid(s))
        .ok_or(UNSUPPORTED)?
        .to_owned();
    let image = c["Image"].as_str().ok_or(BAD)?.to_owned();
    let state = info["State"]["Status"]
        .as_str()
        .unwrap_or("unknown")
        .to_owned();
    let memory = (h["Memory"].as_u64().unwrap_or(0) / 1048576)
        .try_into()
        .map_err(|_| UNSUPPORTED)?;
    let cpu = (h["NanoCpus"].as_u64().unwrap_or(0) / 10_000_000)
        .try_into()
        .map_err(|_| UNSUPPORTED)?;
    let restart = h["RestartPolicy"]["Name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("no")
        .to_owned();
    if !spec::restart(&restart) {
        return Err(UNSUPPORTED);
    }
    let network_mode = h["NetworkMode"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("default")
        .to_owned();
    let networks = info["NetworkSettings"]["Networks"]
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    Ok(ContainerSpec {
        name,
        image,
        state,
        memory,
        cpu,
        restart,
        env: overrides(info)?,
        ports: parse_ports(h)?,
        mounts: parse_mounts(info)?,
        network_mode,
        networks,
    })
}

fn overrides(info: &Value) -> Result<String> {
    let c = &info["Config"];
    let keys = c["Labels"]["org.armguard.overrides"].as_str();
    let defaults: Vec<String> = if keys.is_none() {
        let image = info["Image"].as_str().ok_or(BAD)?;
        output(&[
            "image",
            "inspect",
            "--format",
            "{{json .Config.Env}}",
            image,
        ])
        .ok()
        .and_then(|data| {
            serde_json::from_str::<Option<Vec<String>>>(&data)
                .ok()
                .flatten()
        })
        .unwrap_or_default()
    } else {
        vec![]
    };
    let mut vars = Vec::new();
    for v in c["Env"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let key = v.split_once('=').ok_or(UNSUPPORTED)?.0;
        if keys.map_or_else(
            || !defaults.iter().any(|d| d == v),
            |k| k.split(',').any(|s| s == key),
        ) {
            if v.contains(['\n', '\r']) {
                return Err(UNSUPPORTED);
            }
            vars.push(v);
        }
    }
    let env = vars.join("\n");
    environment(&env)?;
    if env.len() > 32768 {
        return Err(UNSUPPORTED);
    }
    Ok(env)
}

fn validate_bind_source(s: &str) -> Result<()> {
    spec::destination(s)?;
    if s.starts_with("/opt/armguard")
        || s.starts_with("/var/lib/armguard")
        || s.starts_with("/var/backups/armguard")
    {
        return Err((400, "不允许挂载面板内部目录"));
    }
    let p = Path::new(s);
    if !p.exists() || fs::canonicalize(p).ok().as_deref() != Some(p) {
        return Err((400, "宿主机路径不存在或为符号链接，请填写实际绝对路径"));
    }
    Ok(())
}

fn validate_volume_name(s: &str) -> Result<()> {
    if s.is_empty()
        || s.len() > 128
        || !s.as_bytes()[0].is_ascii_alphanumeric()
        || !s
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
    {
        return Err((400, "数据卷名称格式无效"));
    }
    Ok(())
}

fn validate_ports_and_mounts(ports: &[PortSpec], mounts: &[MountSpec]) -> Result<()> {
    let mut seen_ports = BTreeSet::new();
    for p in ports {
        if !(1..=65535).contains(&p.host)
            || (18089..=18091).contains(&p.host)
            || p.container == 0
            || !matches!(p.ip.as_str(), "127.0.0.1" | "0.0.0.0")
            || !matches!(p.proto.as_str(), "tcp" | "udp")
        {
            return Err((400, "主机端口或容器端口无效，且不能占用面板端口"));
        }
        if !seen_ports.insert((p.host, p.proto.as_str())) {
            return Err((400, "存在重复的主机端口映射"));
        }
    }
    let mut seen_dest = BTreeSet::new();
    for m in mounts {
        spec::destination(&m.destination)?;
        if !seen_dest.insert(m.destination.as_str()) {
            return Err((400, "容器内挂载路径不能重复"));
        }
        match m.kind.as_str() {
            "bind" => validate_bind_source(&m.source)?,
            "volume" => validate_volume_name(&m.source)?,
            _ => return Err(BAD),
        }
    }
    Ok(())
}

fn started(id: &str) -> bool {
    std::thread::sleep(std::time::Duration::from_secs(2));
    output(&[
        "inspect",
        "--format",
        "{{.State.Status}} {{.RestartCount}} {{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}",
        id,
    ])
    .is_ok_and(|value| {
        matches!(
            value.as_str(),
            "running 0 none" | "running 0 starting" | "running 0 healthy"
        )
    })
}

fn update_resources(
    id: &str,
    old_mem: u16,
    new_mem: u16,
    swap: i64,
    old_cpu: u16,
    cpu: u16,
    restart: &str,
) -> Result<()> {
    let mut args: Vec<String> = vec!["update".into(), "--restart".into(), restart.into()];
    if new_mem != old_mem {
        if new_mem == 0 {
            args.push("--memory".into());
            args.push("0".into());
            args.push("--memory-swap".into());
            args.push("-1".into());
        } else {
            let old_bytes = (old_mem as i64) * 1048576;
            let new_bytes = (new_mem as i64) * 1048576;
            let swap_bytes: i64 = match swap {
                -1 => -1,
                n if n == 0 || n == old_bytes.saturating_mul(2) => new_bytes.saturating_mul(2),
                n => n.saturating_sub(old_bytes).max(0).saturating_add(new_bytes),
            };
            args.push("--memory".into());
            args.push(format!("{new_mem}m"));
            args.push("--memory-swap".into());
            args.push(swap_bytes.to_string());
        }
    }
    if cpu != old_cpu {
        args.push("--cpus".into());
        args.push(if cpu == 0 {
            "0".into()
        } else {
            format!("{:.2}", cpu as f64 / 100.0)
        });
    }
    args.push(id.into());
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    perform(&arg_refs, FAILED)
}

fn create_from_inspect(
    info: &Value,
    name: &str,
    image: &str,
    memory: u16,
    cpu: u16,
    restart: &str,
    env: &str,
    ports: &[PortSpec],
    mounts: &[MountSpec],
    network_mode: &str,
    networks: &[String],
    previous: (&str, &str),
) -> Result<String> {
    let c = &info["Config"];
    let mut args: Vec<String> = vec![
        "create".into(),
        "--pull=missing".into(),
        "--name".into(),
        name.into(),
        "--restart".into(),
        restart.into(),
    ];
    if memory > 0 {
        args.push(format!("--memory={memory}m"));
    }
    if cpu > 0 {
        args.push(format!("--cpus={:.2}", cpu as f64 / 100.0));
    }
    let host = &info["HostConfig"];
    if host["ReadonlyRootfs"] == true {
        args.push("--read-only".into());
    }
    for opt in host["SecurityOpt"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        args.extend(["--security-opt".into(), opt.into()]);
    }
    if let Some(driver) = host["LogConfig"]["Type"].as_str().filter(|d| !d.is_empty()) {
        args.extend(["--log-driver".into(), driver.into()]);
        for (key, val) in host["LogConfig"]["Config"]
            .as_object()
            .into_iter()
            .flatten()
        {
            args.extend([
                "--log-opt".into(),
                format!("{key}={}", val.as_str().ok_or(UNSUPPORTED)?),
            ]);
        }
    }
    let keys = environment(env)?
        .into_iter()
        .map(|(k, _)| k)
        .collect::<Vec<_>>()
        .join(",");
    if let Some(labels) = c["Labels"].as_object() {
        for (k, v) in labels {
            if matches!(
                k.as_str(),
                "org.armguard.previous"
                    | "org.armguard.previous_restart"
                    | "org.armguard.overrides"
            ) {
                continue;
            }
            if let Some(val) = v.as_str() {
                if !k.contains('\n') && !val.contains('\n') {
                    args.push("--label".into());
                    args.push(format!("{k}={val}"));
                }
            }
        }
    }
    args.push("--label".into());
    args.push(format!("org.armguard.overrides={keys}"));
    args.push("--label".into());
    args.push(format!("org.armguard.previous={}", previous.0));
    args.push("--label".into());
    args.push(format!("org.armguard.previous_restart={}", previous.1));

    if !network_mode.is_empty() && network_mode != "default" && network_mode != "bridge" {
        args.push("--network".into());
        args.push(network_mode.into());
    }
    if network_mode != "host" && network_mode != "none" {
        for p in ports {
            args.push("--publish".into());
            args.push(format!("{}:{}:{}/{}", p.ip, p.host, p.container, p.proto));
        }
    }
    for m in mounts {
        let ro = if m.readonly { ",readonly" } else { "" };
        args.push("--mount".into());
        args.push(format!(
            "type={},source={},target={}{}",
            m.kind, m.source, m.destination, ro
        ));
    }
    if let Some(wd) = c["WorkingDir"].as_str().filter(|s| !s.is_empty()) {
        args.push("--workdir".into());
        args.push(wd.into());
    }
    if let Some(user) = c["User"].as_str().filter(|s| !s.is_empty()) {
        args.push("--user".into());
        args.push(user.into());
    }
    if let Some(pid_lim) = info["HostConfig"]["PidsLimit"].as_i64().filter(|&n| n > 0) {
        args.push(format!("--pids-limit={pid_lim}"));
    }
    let ep: Vec<&str> = c["Entrypoint"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if let Some((first, _)) = ep.split_first() {
        args.push("--entrypoint".into());
        args.push((*first).into());
    }
    let mut cmd = cli();
    if !env.is_empty() {
        args.push("--env-file".into());
        args.push("/dev/stdin".into());
        cmd.stdin(Stdio::piped());
    }
    args.push(image.into());
    for arg in ep.iter().skip(1) {
        args.push((*arg).into());
    }
    for arg in c["Cmd"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        args.push(arg.into());
    }

    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut child = cmd
        .args(&arg_refs)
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
    let new_id = String::from_utf8_lossy(&result.stdout).trim().to_owned();
    if !matches!(network_mode, "host" | "none") {
        for net in networks {
            if net != network_mode && net != "bridge" {
                if perform(&["network", "connect", net, &new_id], FAILED).is_err() {
                    let _ = perform(&["rm", "-f", "-v", &new_id], FAILED);
                    return Err((409, "无法恢复容器网络连接，已还原原容器"));
                }
            }
        }
    }
    Ok(new_id)
}

// Only follow the immutable predecessor recorded on recreate, never a caller-provided target.
pub(super) fn revert(id: &str) -> Result<Value> {
    let missing = (409, "未找到关联的旧容器，或旧容器正在使用");
    owner(id)?;
    let info: Value = serde_json::from_str(&output(&["inspect", "--format", "{{json .}}", id])?)
        .map_err(|_| ENGINE)?;
    let name = info["Name"]
        .as_str()
        .and_then(|s| s.strip_prefix('/'))
        .filter(|s| protocol::container_name_valid(s))
        .ok_or(missing)?;
    let labels = &info["Config"]["Labels"];
    let old = labels["org.armguard.previous"]
        .as_str()
        .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(missing)?;
    let restart = labels["org.armguard.previous_restart"]
        .as_str()
        .filter(|r| spec::restart(r))
        .ok_or(missing)?;
    let saved = format!("ag-old-{}", &old[..12]);
    owner(old)?;
    if output(&["inspect", "--format", "{{.Name}} {{.State.Status}}", old])?
        != format!("/{saved} exited")
    {
        return Err(missing);
    }
    if !matches!(info["State"]["Status"].as_str(), Some("running" | "exited")) {
        return Err((409, "请等待容器启动或停止后再回退"));
    }
    let running = info["State"]["Running"] == true;
    let policy = info["HostConfig"]["RestartPolicy"]["Name"]
        .as_str()
        .filter(|r| !r.is_empty())
        .unwrap_or("no");
    let displaced = format!("ag-old-{}", &id[..12]);
    let rescue = (500, "恢复容器失败，请核对容器名称、状态和端口");
    if running {
        perform(&["stop", "-t", "8", id], FAILED)?
    }
    if perform(&["rename", id, &displaced], FAILED).is_err() {
        if running {
            perform(&["start", id], rescue)?
        }
        return Err(FAILED);
    }
    let mut renamed = false;
    let switch = (|| {
        perform(&["update", "--restart=no", id], FAILED)?;
        perform(&["rename", old, name], FAILED)?;
        renamed = true;
        perform(&["update", "--restart", restart, old], FAILED)?;
        perform(&["start", old], FAILED)?;
        if !started(old) {
            return Err(FAILED);
        }
        Ok(())
    })();
    if switch.is_err() {
        if renamed {
            perform(&["update", "--restart=no", old], rescue)?;
            perform(&["stop", "-t", "8", old], rescue)?;
            perform(&["rename", old, &saved], rescue)?;
        }
        perform(&["rename", id, name], rescue)?;
        perform(&["update", "--restart", policy, id], rescue)?;
        if running {
            perform(&["start", id], rescue)?
        }
        return Err((409, "回退失败，已还原本次操作前的容器"));
    }
    Ok(json!({"saved":displaced}))
}

pub(super) fn handle(req: &Request) -> Result<Value> {
    let id = req.id.as_deref().ok_or(BAD)?;
    let owner_label = owner(id)?;
    if owner_label.starts_with("compose-") {
        return Err((409, "Compose 容器请在「Compose」标签页编辑编排"));
    }
    let raw = output(&["container", "inspect", "--format", "{{json .}}", id])?;
    let info: Value = serde_json::from_str(&raw).map_err(|_| ENGINE)?;
    let current = inspect_spec(id, &info)?;
    if req.action == "settings" {
        return Ok(json!({
            "name": current.name,
            "image": current.image,
            "state": current.state,
            "memory": current.memory,
            "cpu": current.cpu,
            "restart": current.restart,
            "env": current.env,
            "ports": current.ports,
            "mounts": current.mounts,
            "network_mode": current.network_mode,
        }));
    }

    let new_name = req.name.as_deref().unwrap_or(&current.name);
    let new_image = req.image.as_deref().unwrap_or(&current.image);
    let new_mem = req.memory.unwrap_or(current.memory);
    let new_cpu = req.cpu.unwrap_or(current.cpu);
    if new_mem != 0 && !(32..=32768).contains(&new_mem) {
        return Err((400, "内存上限请填写 0（不限制）或 32 至 32768 MiB"));
    }
    if new_cpu != 0 && !(5..=6400).contains(&new_cpu) {
        return Err((400, "CPU 上限请填写 0（不限制）或 0.05 至 64 核"));
    }
    let new_restart = req.restart.as_deref().unwrap_or(&current.restart);
    if !spec::restart(new_restart) {
        return Err(BAD);
    }
    let new_env = req.env.as_deref().unwrap_or(&current.env);
    environment(new_env)?;
    let new_ports = req.ports.as_deref().unwrap_or(&current.ports);
    let new_mounts = req.mounts.as_deref().unwrap_or(&current.mounts);
    let was_running = current.state == "running";
    let want_start = req.start.unwrap_or(was_running);

    let needs_recreate = req.rotate == Some(true)
        || new_image != current.image
        || new_env != current.env
        || new_ports != current.ports.as_slice()
        || new_mounts != current.mounts.as_slice();

    if !needs_recreate {
        let mut renamed = false;
        if new_name != current.name {
            perform(&["rename", id, new_name], FAILED)?;
            renamed = true;
        }
        if new_mem != current.memory || new_cpu != current.cpu || new_restart != current.restart {
            let swap = info["HostConfig"]["MemorySwap"].as_i64().unwrap_or(0);
            if let Err(err) = update_resources(
                id,
                current.memory,
                new_mem,
                swap,
                current.cpu,
                new_cpu,
                new_restart,
            ) {
                if renamed {
                    let _ = perform(&["rename", id, &current.name], FAILED);
                }
                return Err(err);
            }
        }
        if want_start && !was_running {
            perform(&["start", id], FAILED)?;
        } else if !want_start && was_running {
            perform(&["stop", "-t", "8", id], FAILED)?;
        }
        return Ok(json!({"updated":true}));
    }

    validate_ports_and_mounts(new_ports, new_mounts)?;
    if matches!(current.network_mode.as_str(), "none" | "host") && !new_ports.is_empty() {
        return Err((409, "当前网络模式不支持端口映射"));
    }
    if new_image == current.image
        && req.rotate != Some(true)
        && output(&["image", "inspect", "--format", "{{.Id}}", new_image])? != info["Image"]
    {
        return Err((409, "镜像标签已变更，请确认更新镜像后重建"));
    }
    let h = &info["HostConfig"];
    if h["Privileged"] == true
        || ["CapAdd", "CapDrop", "Devices", "DeviceRequests", "Tmpfs"]
            .iter()
            .any(|k| {
                h[*k].as_array().is_some_and(|v| !v.is_empty())
                    || h[*k].as_object().is_some_and(|v| !v.is_empty())
            })
    {
        return Err((
            409,
            "无法完整保留容器的特殊设备、权限或临时挂载，已保留原容器",
        ));
    }
    if req.rotate == Some(true)
        || (new_image != current.image
            && output(&["image", "inspect", "--format", "{{.Id}}", new_image]).is_err())
    {
        perform(&["pull", new_image], (502, "镜像拉取失败，原容器仍在运行"))?;
    }

    let saved = format!("ag-old-{}", &id[..12]);
    let restore = (500, "原容器恢复失败，请在 Docker 中核对 ag-old 容器和端口");
    if was_running {
        perform(&["stop", "-t", "8", id], FAILED)?;
    }
    if perform(&["rename", id, &saved], FAILED).is_err() {
        if was_running {
            let _ = perform(&["start", id], restore);
        }
        return Err(FAILED);
    }
    let result = perform(&["update", "--restart=no", id], FAILED)
        .and_then(|_| {
            create_from_inspect(
                &info,
                new_name,
                new_image,
                new_mem,
                new_cpu,
                new_restart,
                new_env,
                new_ports,
                new_mounts,
                &current.network_mode,
                &current.networks,
                (id, &current.restart),
            )
        })
        .and_then(|nid| {
            if want_start {
                if perform(&["start", &nid], FAILED).is_err() || !started(&nid) {
                    let _ = perform(&["rm", "-f", "-v", &nid], restore);
                    return Err(FAILED);
                }
            }
            Ok(json!({"saved":saved}))
        });
    if result.is_err() {
        perform(&["rename", id, &current.name], restore)?;
        perform(&["update", "--restart", &current.restart, id], restore)?;
        if was_running {
            perform(&["start", id], restore)?;
        }
        return Err((409, "容器重建或启动失败，已恢复原容器"));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_ports_and_mounts() {
        let p = |host| PortSpec {
            ip: "127.0.0.1".into(),
            host,
            container: 80,
            proto: "tcp".into(),
        };
        assert!(validate_ports_and_mounts(&[p(8080)], &[]).is_ok());
        assert!(validate_ports_and_mounts(&[p(18089)], &[]).is_err());
        assert!(validate_ports_and_mounts(&[p(8080), p(8080)], &[]).is_err());
        let dup = vec![
            MountSpec {
                kind: "volume".into(),
                source: "vol_a".into(),
                destination: "/data".into(),
                readonly: false,
            },
            MountSpec {
                kind: "volume".into(),
                source: "vol_b".into(),
                destination: "/data".into(),
                readonly: true,
            },
        ];
        assert!(validate_ports_and_mounts(&[], &dup).is_err());
    }
}

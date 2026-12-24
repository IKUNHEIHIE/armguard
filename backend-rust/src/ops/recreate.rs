//! Reconstruct only the configuration supported by the independent container form.
use super::*;
const UNSUPPORTED: Failure = (
    409,
    "配置无法完整保留，请使用新建容器。仅支持标准网络、单端口和单个命名卷或目录。",
);
fn config(id: &str, info: &Value) -> Result<Request> {
    let c = &info["Config"];
    let h = &info["HostConfig"];
    let name = info["Name"]
        .as_str()
        .and_then(|s| s.strip_prefix("/agc-"))
        .filter(|s| protocol::name_valid(s))
        .ok_or(UNSUPPORTED)?;
    let mut spec = Request {
        engine: "docker".into(),
        action: "create".into(),
        name: Some(name.into()),
        image: Some(c["Image"].as_str().ok_or(BAD)?.into()),
        restart: Some(h["RestartPolicy"]["Name"].as_str().ok_or(BAD)?.into()),
        memory: Some(
            (h["Memory"].as_u64().ok_or(BAD)? / 1048576)
                .try_into()
                .map_err(|_| BAD)?,
        ),
        cpu: Some(
            (h["NanoCpus"].as_u64().ok_or(BAD)? / 10000000)
                .try_into()
                .map_err(|_| BAD)?,
        ),
        ..Default::default()
    };
    let nets = info["NetworkSettings"]["Networks"]
        .as_object()
        .ok_or(UNSUPPORTED)?;
    for net in nets.keys() {
        match net.as_str() {
            "ag-db-private" => spec.database_network = Some(true),
            "bridge" if spec.network.is_none() => {}
            "none" if h["NetworkMode"] == "none" && nets.len() == 1 => {}
            n if spec.network.is_none() && !nets.contains_key("bridge") => {
                spec.network = Some(n.strip_prefix("agn-").ok_or(UNSUPPORTED)?.into())
            }
            _ => return Err(UNSUPPORTED),
        }
    }
    if let Some(ports) = h["PortBindings"].as_object() {
        for (dst, bind) in ports {
            if spec.port.is_some() || bind.as_array().map(Vec::len) != Some(1) {
                return Err(UNSUPPORTED);
            }
            spec.container_port = Some(
                dst.strip_suffix("/tcp")
                    .and_then(|s| s.parse().ok())
                    .ok_or(UNSUPPORTED)?,
            );
            spec.port = Some(
                bind[0]["HostPort"]
                    .as_str()
                    .and_then(|s| s.parse().ok())
                    .ok_or(UNSUPPORTED)?,
            );
            spec.publish_all = Some(match bind[0]["HostIp"].as_str() {
                Some("127.0.0.1") => false,
                Some("0.0.0.0") => true,
                _ => return Err(UNSUPPORTED),
            });
        }
    }
    for mount in info["Mounts"].as_array().ok_or(UNSUPPORTED)? {
        if spec.destination.is_some() {
            return Err(UNSUPPORTED);
        }
        spec.destination = Some(mount["Destination"].as_str().ok_or(UNSUPPORTED)?.into());
        spec.readonly = Some(mount["RW"] == false);
        match mount["Type"].as_str() {
            Some("volume") => {
                spec.volume = Some(
                    mount["Name"]
                        .as_str()
                        .and_then(|s| s.strip_prefix("agv-"))
                        .ok_or(UNSUPPORTED)?
                        .into(),
                )
            }
            Some("bind") => spec.mount = Some(mount["Source"].as_str().ok_or(UNSUPPORTED)?.into()),
            _ => return Err(UNSUPPORTED),
        }
    }
    if !spec.valid() || info["Id"] != id {
        return Err(UNSUPPORTED);
    }
    Ok(spec)
}
fn overrides(info: &Value) -> Result<String> {
    let c = &info["Config"];
    let keys = c["Labels"]["org.armguard.overrides"].as_str();
    let defaults: Vec<String> = if keys.is_none() {
        let image = info["Image"].as_str().ok_or(BAD)?;
        let data = output(&[
            "image",
            "inspect",
            "--format",
            "{{json .Config.Env}}",
            image,
        ])?;
        serde_json::from_str::<Option<Vec<String>>>(&data)
            .map_err(|_| ENGINE)?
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
            vars.push(v)
        }
    }
    let env = vars.join("\n");
    environment(&env)?;
    if env.len() > 8192 {
        return Err(UNSUPPORTED);
    }
    Ok(env)
}
fn started(id: &str) -> bool {
    std::thread::sleep(std::time::Duration::from_secs(2));
    output(&["inspect","--format","{{.State.Status}} {{.RestartCount}} {{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}",id])
        .is_ok_and(|value|matches!(value.as_str(),"running 0 none"|"running 0 starting"|"running 0 healthy"))
}
fn preflight(next: &Request) -> Result<()> {
    if let Some(path) = &next.mount {
        spec::host(path)?;
    }
    if let Some(dest) = &next.destination {
        spec::destination(dest)?;
    }
    if let Some(volume) = &next.volume {
        if !volumes()?.contains(volume) {
            return Err((409, "挂载卷已不存在，原容器未变更"));
        }
    }
    if let Some(network) = &next.network {
        network_id(network)?;
    }
    if next.database_network == Some(true) {
        output(&["network", "inspect", "--format", "{{.Id}}", "ag-db-private"])
            .map_err(|_| (409, "数据库网络不存在，原容器未变更"))?;
    }
    if let Some(port) = next.port {
        spec::port(port, next.container_port.ok_or(BAD)?)?;
    }
    Ok(())
}
// Only follow the immutable predecessor recorded by launch(), never a caller-provided target.
pub(super) fn revert(id: &str) -> Result<Value> {
    let missing = (409, "未找到关联的旧容器，或旧容器正在使用");
    if owner(id)? != "standalone" {
        return Err(missing);
    }
    let info: Value = serde_json::from_str(&output(&["inspect", "--format", "{{json .}}", id])?)
        .map_err(|_| ENGINE)?;
    let name = info["Name"]
        .as_str()
        .and_then(|s| s.strip_prefix('/'))
        .filter(|s| s.strip_prefix("agc-").is_some_and(protocol::name_valid))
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
    if owner(old)? != "standalone"
        || output(&["inspect", "--format", "{{.Name}} {{.State.Status}}", old])?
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
        .filter(|r| spec::restart(r))
        .ok_or(BAD)?;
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
    if owner(id)? != "standalone" {
        return Err(BAD);
    }
    let raw = output(&["container", "inspect", "--format", "{{json .}}", id])?;
    let info: Value = serde_json::from_str(&raw).map_err(|_| ENGINE)?;
    let mut next = config(id, &info)?;
    // Recreating a network-disabled container must not attach it to the default bridge.
    let isolated = info["HostConfig"]["NetworkMode"] == "none";
    if isolated
        && (next.port.is_some() || next.network.is_some() || next.database_network.is_some())
    {
        return Err(UNSUPPORTED);
    }
    if req.action == "settings" {
        return Ok(
            json!({"env":overrides(&info)?,"image":next.image,"memory":next.memory,"cpu":next.cpu,"restart":next.restart,"port":next.port,"container_port":next.container_port}),
        );
    }
    if info["State"]["Status"] != "running" {
        return Err((409, "请先启动容器"));
    }
    let env = req.env.as_deref().ok_or(BAD)?;
    environment(env)?;
    next.env = Some(env.to_owned());
    let restart = next.restart.clone().ok_or(UNSUPPORTED)?;
    if !spec::restart(&restart) {
        return Err(UNSUPPORTED);
    }
    if let Some(mode) = &req.restart {
        if !spec::restart(mode) {
            return Err(BAD);
        }
        next.restart = Some(mode.clone());
    }
    next.memory = req.memory.or(next.memory);
    next.cpu = req.cpu.or(next.cpu);
    if !(32..=32768).contains(&next.memory.unwrap_or(0))
        || !(5..=6400).contains(&next.cpu.unwrap_or(0))
    {
        return Err(BAD);
    }
    if let Some(port) = req.port {
        if next.port.is_none() {
            return Err(UNSUPPORTED);
        }
        let dst = req.container_port.or(next.container_port).ok_or(BAD)?;
        spec::port(port, dst)?;
        next.port = Some(port);
        next.container_port = Some(dst);
    }
    preflight(&next)?;
    let image = next.image.as_deref().ok_or(BAD)?;
    if req.rotate == Some(true) {
        perform(&["pull", image], (502, "镜像拉取失败，原容器仍在运行"))?
    } else if output(&["image", "inspect", "--format", "{{.Id}}", image])? != info["Image"] {
        return Err((409, "本地镜像已变化，请选择同时更新镜像或还原原标签"));
    }
    let original = format!("agc-{}", next.name.as_deref().ok_or(BAD)?);
    let saved = format!("ag-old-{}", &id[..12]);
    let restore = (500, "原容器恢复失败，请在 Docker 中核对 ag-old 容器和端口");
    perform(&["stop", "-t", "8", id], FAILED)?;
    if perform(&["rename", id, &saved], FAILED).is_err() {
        perform(&["start", id], restore)?;
        return Err(FAILED);
    }
    let result = perform(&["update", "--restart=no", id], FAILED)
        .and_then(|_| launch(&next, isolated, Some((id, &restart))))
        .and_then(|new| {
            let nid = new["id"].as_str().ok_or(FAILED)?;
            if !started(nid) {
                perform(&["rm", "-f", "-v", nid], restore)?;
                return Err(FAILED);
            }
            Ok(json!({"saved":saved}))
        });
    if result.is_err() {
        perform(&["rename", id, &original], restore)?;
        perform(&["update", "--restart", &restart, id], restore)?;
        perform(&["start", id], restore)?;
        return Err((409, "新容器启动失败，已恢复原容器"));
    }
    result
}

//! Convert a small Compose document into an isolated, panel-owned project.
use super::*;
use std::collections::BTreeSet;
const INVALID:Failure=(400,"请检查 Compose 格式，仅支持镜像、环境变量、端口、挂载、依赖、启动命令、重启策略、CPU、内存和数据库网络");
pub(super) fn port(n: u16, target: u16) -> Result<()> {
    if n < 1024 || (18089..=18091).contains(&n) || target == 0 {
        return Err((400, "主机端口应为 1024 至 65535，不能占用面板端口"));
    }
    Ok(())
}
pub(super) fn restart(s: &str) -> bool {
    matches!(s, "no" | "always" | "unless-stopped" | "on-failure")
}
pub(super) fn destination(s: &str) -> Result<()> {
    if s.len() > 1024
        || !s.starts_with('/')
        || s[1..].split('/').any(|p| matches!(p, "" | "." | ".."))
        || s.contains([',', ':', '"', '$'])
        || s.chars().any(char::is_control)
    {
        return Err((400, "请填写完整的挂载路径，不要包含逗号、冒号或相对路径"));
    }
    Ok(())
}
pub(super) fn host(s: &str) -> Result<()> {
    destination(s)?;
    let p = Path::new(s);
    if !["/www/wwwroot/", "/srv/", "/mnt/", "/data/", "/opt/"]
        .iter()
        .any(|base| s.starts_with(base))
        || s.starts_with("/opt/armguard")
        || !p.is_dir()
        || fs::canonicalize(p).ok().as_deref() != Some(p)
    {
        return Err((
            400,
            "请选择 /www/wwwroot、/srv、/mnt、/data 或 /opt 下的已有目录，不支持链接和面板目录",
        ));
    }
    Ok(())
}
fn simple(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
fn strings(v: &Value) -> Result<Vec<&str>> {
    v.as_array()
        .ok_or(INVALID)?
        .iter()
        .map(|n| n.as_str().ok_or(INVALID))
        .collect()
}
pub(super) fn normalize(src: &Value, project: &str) -> Result<Value> {
    if src.to_string().len() > 48000 || src.to_string().contains('$') {
        return Err((400, "编排上限 48 KB，不支持变量插值，请填写实际配置"));
    }
    if src
        .as_object()
        .ok_or(INVALID)?
        .keys()
        .any(|k| !matches!(k.as_str(), "services" | "volumes" | "networks" | "version"))
    {
        return Err(INVALID);
    }
    let services = src["services"].as_object().ok_or(INVALID)?;
    if !(1..=12).contains(&services.len()) {
        return Err((400, "编排需要 1 至 12 个服务"));
    }
    let mut doc = json!({"services":{}});
    let mut volumes = BTreeSet::new();
    if let Some(defs) = src.get("volumes") {
        for (k, v) in defs.as_object().ok_or(INVALID)? {
            if !simple(k) || !(v.is_null() || *v == json!({})) {
                return Err(INVALID);
            }
            volumes.insert(k.as_str());
        }
    }
    if let Some(n) = src.get("networks") {
        for (k, v) in n.as_object().ok_or(INVALID)? {
            if !(k == "default" && (v.is_null() || *v == json!({}))
                || k == "ag-db-private" && *v == json!({"external":true}))
            {
                return Err(INVALID);
            }
        }
    }
    let mut ports = BTreeSet::new();
    for (name, s) in services {
        if !simple(name)
            || s.as_object().ok_or(INVALID)?.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "image"
                        | "restart"
                        | "ports"
                        | "volumes"
                        | "environment"
                        | "depends_on"
                        | "command"
                        | "mem_limit"
                        | "cpus"
                        | "networks"
                )
            })
        {
            return Err(INVALID);
        }
        let image = s["image"]
            .as_str()
            .filter(|im| protocol::image_valid(im))
            .ok_or(INVALID)?;
        let mut out = service(image, project);
        out.as_object_mut().unwrap().remove("network_mode");
        out["pull_policy"] = json!("missing");
        let policy = s
            .get("restart")
            .map_or(Some("unless-stopped"), Value::as_str)
            .filter(|r| restart(r))
            .ok_or(INVALID)?;
        out["restart"] = json!(policy);
        let mem = s
            .get("mem_limit")
            .map_or(Some("128m"), Value::as_str)
            .and_then(|n| n.strip_suffix(['m', 'M']))
            .and_then(|n| n.parse::<u16>().ok())
            .filter(|m| (32..=32768).contains(m))
            .ok_or((400, "内存格式如 256m，支持 32 至 32768 MiB"))?;
        out["mem_limit"] = json!(format!("{mem}m"));
        if let Some(n) = s.get("cpus") {
            out["cpus"] = json!(n
                .as_f64()
                .filter(|x| (0.05..=64.).contains(x))
                .ok_or(INVALID)?);
        }
        if let Some(n) = s.get("networks") {
            for net in strings(n)? {
                if net == "ag-db-private" {
                    doc["networks"]["ag-db-private"] = json!({"external":true})
                } else if net != "default" {
                    return Err(INVALID);
                } else {
                    doc["networks"]["default"] = json!({});
                }
            }
            out["networks"] = n.clone();
        }
        if let Some(p) = s.get("ports") {
            let mut result = vec![];
            for text in strings(p)? {
                let parts = text.split(':').collect::<Vec<_>>();
                let (ip, h, t) = match parts.as_slice() {
                    [h, t] => ("127.0.0.1", h, t),
                    [ip, h, t] if matches!(*ip, "127.0.0.1" | "0.0.0.0") => (*ip, h, t),
                    _ => return Err(INVALID),
                };
                let h = h.parse::<u16>().map_err(|_| INVALID)?;
                let t = t.parse::<u16>().map_err(|_| INVALID)?;
                port(h, t)?;
                if !ports.insert(h) {
                    return Err((400, "宿主机端口重复"));
                }
                result.push(format!("{ip}:{h}:{t}"))
            }
            out["ports"] = json!(result)
        }
        if let Some(v) = s.get("volumes") {
            for text in strings(v)? {
                let mut parts = text.split(':');
                let source = parts.next().ok_or(INVALID)?;
                let target = parts.next().ok_or(INVALID)?;
                destination(target)?;
                if source.starts_with('/') {
                    host(source)?
                } else if simple(source) {
                    volumes.insert(source);
                } else {
                    return Err(INVALID);
                }
                if !matches!(parts.next(), None | Some("ro" | "rw")) || parts.next().is_some() {
                    return Err(INVALID);
                }
            }
            out["volumes"] = v.clone()
        }
        if let Some(env) = s.get("environment") {
            let lines = if let Some(map) = env.as_object() {
                map.iter()
                    .map(|(k, v)| {
                        if k.contains('=') || v.is_null() || v.is_array() || v.is_object() {
                            return Err(INVALID);
                        }
                        Ok(format!(
                            "{k}={}",
                            v.as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| v.to_string())
                        ))
                    })
                    .collect::<Result<Vec<_>>>()?
            } else {
                strings(env)?.into_iter().map(str::to_owned).collect()
            };
            if lines.iter().any(|s| s.contains(['\n', '\r'])) {
                return Err(INVALID);
            }
            environment(&lines.join("\n"))?;
            out["environment"] = json!(lines)
        }
        if let Some(deps) = s.get("depends_on") {
            if strings(deps)?.iter().any(|k| !services.contains_key(*k)) {
                return Err(INVALID);
            }
            out["depends_on"] = deps.clone();
        }
        if let Some(cmd) = s.get("command") {
            if !cmd.is_string() {
                strings(cmd)?;
            }
            out["command"] = cmd.clone()
        }
        doc["services"][name] = out
    }
    for name in volumes {
        doc["volumes"][name] = json!({});
    }
    Ok(doc)
}
pub(super) fn store(path: &str, doc: &Value) -> Result<()> {
    let tmp = format!("{path}.new");
    fs::write(&tmp, doc.to_string())
        .and_then(|_| fs::rename(tmp, path))
        .map_err(|_| IO)
}
pub(super) fn read(path: &str) -> Result<Value> {
    let bytes = fs::read(path).map_err(|_| IO)?;
    let id = format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(&bytes));
    let mut doc: Value = serde_json::from_slice(&bytes).map_err(|_| IO)?;
    for service in doc["services"].as_object_mut().ok_or(IO)?.values_mut() {
        if service.get("network_mode").is_some() {
            return Err((409, "旧版离线项目请保留原配置或新建项目"));
        }
        let fields = service.as_object_mut().ok_or(IO)?;
        for key in [
            "labels",
            "security_opt",
            "pids_limit",
            "logging",
            "pull_policy",
        ] {
            fields.remove(key);
        }
    }
    Ok(json!({"compose":doc,"id":id}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn port_and_project() {
        let input = json!({"services":{"web":{"image":"nginx:alpine","ports":["9000:80"],"depends_on":["db"]},"db":{"image":"redis:7-alpine","volumes":["cache:/data"]}}});
        let doc = normalize(&input, "test").unwrap();
        assert_eq!(doc["services"]["web"]["ports"][0], "127.0.0.1:9000:80");
        assert!(doc["volumes"]["cache"].is_object());
        assert!(normalize(
            &json!({"services":{"web":{"image":"nginx","privileged":true}}}),
            "test"
        )
        .is_err());
        assert!(port(18089, 80).is_err());
    }
}

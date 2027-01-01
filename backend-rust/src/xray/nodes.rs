use super::*;
mod profiles;
pub(super) mod transport;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use profiles::{account_key, accounts, identity};
use rand_core::{OsRng, RngCore};
use std::net::{IpAddr, TcpListener};
const FORMAT: Failure = (422, "此入站或传输包含无法完整导出的参数，请查看高级配置");
const CONFLICT: Failure = (409, "端口已被占用或预留，请换一个端口");
#[derive(Clone)]
pub struct Node {
    pub file: String,
    index: usize,
    pub v: Value,
    pub disabled: bool,
}
impl Node {
    pub fn id(&self) -> String {
        let tag = s(&self.v["tag"]);
        if tag.is_empty() {
            format!("{}:{}", self.file, self.v["port"])
        } else {
            format!("tag:{tag}")
        }
    }
    fn info<'a>(&self, p: &'a Plan) -> &'a Value {
        &p.meta["nodes"][self.id()]
    }
    fn title(&self, p: &Plan) -> String {
        let name = s(&self.info(p)["name"]);
        if !name.is_empty() {
            return name.to_owned();
        }
        if !s(&self.v["tag"]).is_empty() {
            return s(&self.v["tag"]).to_owned();
        }
        format!("{} · {}", s(&self.v["protocol"]), self.v["port"])
    }
    fn remove(&self, p: &mut Plan) -> Result<()> {
        if self.disabled {
            p.meta["disabled"]
                .as_array_mut()
                .ok_or(STALE)?
                .remove(self.index);
        } else {
            let mut v = p.json(&self.file)?;
            v["inbounds"]
                .as_array_mut()
                .ok_or(STALE)?
                .remove(self.index);
            p.put(&self.file, &v)?;
        }
        Ok(())
    }
    fn insert(&self, p: &mut Plan) -> Result<()> {
        if self.disabled {
            p.meta["disabled"]
                .as_array_mut()
                .ok_or(STALE)?
                .push(json!({"file":self.file,"inbound":self.v,"position":self.index}));
        } else {
            let mut v = p.json(&self.file)?;
            if v["inbounds"].is_null() {
                v["inbounds"] = json!([])
            }
            let rows = v["inbounds"].as_array_mut().ok_or(UNSAFE)?;
            rows.insert(self.index.min(rows.len()), self.v.clone());
            p.put(&self.file, &v)?;
        }
        Ok(())
    }
}
pub fn all(p: &Plan) -> Vec<Node> {
    let mut rows = vec![];
    for file in p.files.keys() {
        if let Ok(d) = p.json(file) {
            for (index, v) in arr(&d["inbounds"]).iter().enumerate() {
                rows.push(Node {
                    file: file.clone(),
                    index,
                    v: v.clone(),
                    disabled: false,
                });
            }
        }
    }
    for (index, n) in arr(&p.meta["disabled"]).iter().enumerate() {
        rows.push(Node {
            file: s(&n["file"]).into(),
            index,
            v: n["inbound"].clone(),
            disabled: true,
        });
    }
    rows
}
fn find(p: &Plan, id: &str) -> Result<Node> {
    let mut it = all(p).into_iter().filter(|n| n.id() == id);
    let n = it.next().ok_or(STALE)?;
    if it.next().is_some() {
        return Err(UNSAFE);
    }
    Ok(n)
}
pub(super) fn port(v: &Value) -> u16 {
    v.as_u64()
        .and_then(|u| u.try_into().ok())
        .or_else(|| s(v).parse().ok())
        .unwrap_or_default()
}
fn tcp(v: &Value) -> bool {
    matches!(
        transport::network(&v["streamSettings"]),
        "tcp" | "ws" | "xhttp"
    )
}
fn available(n: u16) -> bool {
    n != 0
        && TcpListener::bind(("0.0.0.0", n)).is_ok()
        && (!Path::new("/proc/net/tcp6").exists() || TcpListener::bind(("::", n)).is_ok())
}
fn reserved_ports() -> Vec<u16> {
    let env = output(
        "/usr/bin/systemctl",
        &[
            "show",
            "armguard-v1.service",
            "--property=Environment",
            "--value",
        ],
    );
    let mut ports: Vec<_> = [
        "ARMGUARD_PORT",
        "ARMGUARD_TERMINAL_PORT",
        "ARMGUARD_PREVIEW_PORT",
        "ARMGUARD_HTTPS_PORT",
    ]
    .iter()
    .zip([18089, 18091, 18090, 0])
    .map(|(name, default)| {
        env.split_whitespace()
            .find_map(|part| part.strip_prefix(&format!("{name}="))?.parse::<u16>().ok())
            .unwrap_or(default)
    })
    .collect();
    if let Some(port) = crate::firewall::detect_panel_entry_port() {
        ports.push(port)
    }
    ports
}
pub fn free_ports(p: &Plan, skip_443: bool) -> (Option<u16>, Option<u16>) {
    let reserved = reserved_ports();
    let rows = all(p);
    let free = |&n: &u16| {
        !reserved.contains(&n) && !rows.iter().any(|i| port(&i.v["port"]) == n) && available(n)
    };
    let secure = [443, 8443, 9443, 2083, 2053, 4443, 8444, 9444]
        .into_iter()
        .chain(10443..10475)
        .find(|n| (!skip_443 || *n != 443) && free(n));
    (secure, (1080..1100).find(free))
}
pub fn listening(p: &Plan, pid: &str) -> bool {
    let sockets = output("/usr/bin/ss", &["-H", "-lntp"]);
    all(p)
        .iter()
        .filter(|n| {
            !n.disabled
                && matches!(s(&n.v["protocol"]), "vless" | "vmess" | "socks")
                && tcp(&n.v)
                && port(&n.v["port"]) != 0
        })
        .all(|n| bound_to(&sockets, pid, port(&n.v["port"])))
}
fn bound_to(sockets: &str, pid: &str, port: u16) -> bool {
    let process = format!("pid={pid},");
    let suffix = format!(":{port}");
    sockets.lines().any(|l| {
        l.contains(&process)
            && l.split_whitespace()
                .nth(3)
                .is_some_and(|a| a.ends_with(&suffix))
    })
}
pub fn summary(i: &Instance) -> Result<Vec<Value>> {
    let sockets = if i.active {
        output("/usr/bin/ss", &["-H", "-lntp"])
    } else {
        String::new()
    };
    let pid = output(
        "/usr/bin/systemctl",
        &["show", &i.unit, "--property=MainPID", "--value"],
    );
    let mut rows = vec![];
    for n in all(&i.plan) {
        let v = &n.v;
        let meta = n.info(&i.plan);
        let clients: Vec<_> = accounts(v)
            .iter()
            .enumerate()
            .map(|(j, c)| {
                let label = s(&meta["devices"][identity(v, c)]);
                if label.is_empty() {
                    format!("设备 {}", j + 1)
                } else {
                    label.into()
                }
            })
            .collect();
        let bound = if n.disabled || !i.active || !tcp(v) || port(&v["port"]) == 0 {
            None
        } else {
            Some(bound_to(&sockets, &pid, port(&v["port"])))
        };
        rows.push(json!({"bound":bound,"id":n.id(),"name":n.title(&i.plan),"file":n.file,"port":v["port"],"disabled":n.disabled,
 "security":v["streamSettings"]["security"],"protocol":v["protocol"],"network":transport::network(&v["streamSettings"]),
 "host":meta["host"],"publicPort":meta["publicPort"],"shared":meta["shared"]==true,"portMode":meta["portMode"],"devices":clients,"cert":meta["cert"],"expiry":certs::expiry(v)}));
    }
    Ok(rows)
}
fn key() -> String {
    let mut b = [0u8; 32];
    OsRng.fill_bytes(&mut b);
    b[0] &= 248;
    b[31] &= 127;
    b[31] |= 64;
    B64.encode(b)
}
fn public(private: &str) -> Result<String> {
    // RFC 8410 PKCS#8 wrapper. Pass private material through stdin, never argv.
    let b = B64.decode(private).map_err(|_| FORMAT)?;
    if b.len() != 32 {
        return Err(FORMAT);
    }
    let mut der = vec![
        0x30, 0x2e, 2, 1, 0, 0x30, 5, 6, 3, 0x2b, 0x65, 0x6e, 4, 0x22, 4, 0x20,
    ];
    der.extend_from_slice(&b);
    let pubkey = command(
        "/usr/bin/openssl",
        &["pkey", "-inform", "DER", "-pubout", "-outform", "DER"],
        &der,
        "4",
    )?;
    if pubkey.len() != 44 {
        return Err(FORMAT);
    }
    Ok(B64.encode(&pubkey[12..]))
}
fn enc(t: &str) -> String {
    t.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}
fn hostname(h: &str) -> bool {
    domain_valid(h)
        || h.parse::<IpAddr>()
            .is_ok_and(|a| !a.is_unspecified() && !a.is_multicast())
}
fn link(n: &Node, p: &Plan, d: &Value) -> Result<String> {
    let v = &n.v;
    let st = &v["streamSettings"];
    let sec = s(&st["security"]);
    let meta = n.info(p);
    let host = if !s(&d["host"]).is_empty() {
        s(&d["host"])
    } else {
        s(&meta["host"])
    };
    let dst = if port(&meta["publicPort"]) > 0 {
        port(&meta["publicPort"])
    } else {
        port(&v["port"])
    };
    if !hostname(host) || dst == 0 {
        return Err((400, "请填写客户端可连接的域名或 IP 和端口"));
    }
    let c = accounts(v)
        .get(d["device"].as_u64().unwrap_or(0) as usize)
        .ok_or(FORMAT)?;
    if v["protocol"] == "socks" || v["protocol"] == "vmess" {
        return profiles::share(n, p, c, host, dst);
    }
    if !tcp(v)
        || v["protocol"] != "vless"
        || v["settings"]["decryption"] != "none"
        || s(&c["id"]).is_empty()
        || !matches!(s(&st["tcpSettings"]["header"]["type"]), "" | "none")
        || !matches!(s(&st["rawSettings"]["header"]["type"]), "" | "none")
        || st["security"] == "tls"
            && st["tlsSettings"]["rejectUnknownSni"] == true
            && s(&meta["sni"]).is_empty()
            && s(&st["tlsSettings"]["serverName"]).is_empty()
        || n.disabled
    {
        return Err(FORMAT);
    }
    let http = transport::read(st)?;
    if !transport::compatible(http.network, "vless", sec)
        || (http.network != "tcp" && !s(&c["flow"]).is_empty())
    {
        return Err(FORMAT);
    }
    let mut args = vec![
        ("encryption", "none".into()),
        ("security", sec.to_owned()),
        ("type", http.network.into()),
    ];
    if !s(&c["flow"]).is_empty() {
        args.push(("flow", s(&c["flow"]).into()))
    }
    match sec {
        "reality" => {
            let r = &st["realitySettings"];
            if s(&r["serverNames"][0]).is_empty()
                || r["shortIds"][0].as_str().is_none()
                || !s(&r["mldsa65Seed"]).is_empty()
            {
                return Err(FORMAT);
            }
            args.extend([
                ("sni", s(&r["serverNames"][0]).into()),
                ("fp", profiles::fingerprint(meta)?.into()),
                ("pbk", public(s(&r["privateKey"]))?),
                ("sid", s(&r["shortIds"][0]).into()),
            ]);
        }
        "tls" => {
            let t = &st["tlsSettings"];
            let name = [s(&meta["sni"]), s(&t["serverName"]), host]
                .into_iter()
                .find(|n| !n.is_empty())
                .ok_or(FORMAT)?;
            args.push(("sni", name.to_owned()));
            if !s(&meta["fingerprint"]).is_empty() {
                args.push(("fp", profiles::fingerprint(meta)?.into()));
            }
            if s(&meta["cert"]).starts_with("self/") {
                let path = s(&t["certificates"][0]["certificateFile"]);
                let pin = certs::pinned(path).ok_or(FORMAT)?;
                args.push(("pcs", pin));
            }
            if !arr(&t["alpn"]).is_empty() {
                args.push((
                    "alpn",
                    arr(&t["alpn"]).iter().map(s).collect::<Vec<_>>().join(","),
                ))
            }
        }
        _ => return Err(FORMAT),
    }
    if http.network != "tcp" {
        args.push(("path", http.path.into()));
        if !http.host.is_empty() {
            args.push(("host", http.host.into()));
        }
        if http.network == "xhttp" {
            args.push(("mode", http.mode.into()));
        }
    }
    let query = args
        .iter()
        .map(|(k, v)| format!("{k}={}", enc(v)))
        .collect::<Vec<_>>()
        .join("&");
    let address = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    Ok(format!(
        "vless://{}@{address}:{dst}?{query}#{}",
        enc(s(&c["id"])),
        enc(&n.title(p))
    ))
}
const MASK: &str = "__KEEP_SECRET__";
pub fn read(i: &Instance, action: &str, d: &Value) -> Result<Value> {
    let n = find(&i.plan, s(&d["id"]))?;
    if action == "share" {
        return Ok(json!({"link":link(&n,&i.plan,d)?}));
    }
    let mut inbound = n.v.clone();
    profiles::mask(&mut inbound);
    for field in ["privateKey", "mldsa65Seed"] {
        if inbound["streamSettings"]["realitySettings"][field].is_string() {
            inbound["streamSettings"]["realitySettings"][field] = json!(MASK)
        }
    }
    if arr(&inbound["streamSettings"]["tlsSettings"]["certificates"])
        .iter()
        .any(|c| !c["key"].is_null())
    {
        return Err((409, "包含内嵌私钥的配置请在宿主机管理"));
    }
    let transport = transport::read(&inbound["streamSettings"]).ok();
    Ok(json!({"inbound":inbound,"meta":n.info(&i.plan),"transport":transport}))
}

fn random_sid() -> String {
    format!("{:016x}", OsRng.next_u64())
}
fn valid_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}
fn build(i: &Instance, d: &Value, n: &mut Node, meta: &mut Value, clone: bool) -> Result<()> {
    let old = &n.v;
    let addr = s(&d["host"]);
    if !hostname(addr) || !d["publicPort"].is_null() && port(&d["publicPort"]) == 0 {
        return Err(INVALID);
    }
    let name = s(&d["name"]).trim();
    if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
        return Err(INVALID);
    }
    meta["name"] = json!(name);
    meta["host"] = json!(addr);
    meta["publicPort"] = d["publicPort"].clone();
    let mut v = old.clone();
    let custom = d["inbound"].is_object();
    if custom {
        v = d["inbound"].clone();
        profiles::restore(&mut v, old)?;
        if v["streamSettings"]["security"] != "tls"
            || v["streamSettings"]["tlsSettings"]["certificates"]
                != old["streamSettings"]["tlsSettings"]["certificates"]
        {
            meta["cert"] = Value::Null;
        }
        if v["tag"] != old["tag"] && !old.is_null() && !clone {
            return Err((409, "请保留原入站 tag，避免破坏路由引用"));
        }
        for field in ["privateKey", "mldsa65Seed"] {
            if v["streamSettings"]["realitySettings"][field] == MASK {
                v["streamSettings"]["realitySettings"][field] =
                    old["streamSettings"]["realitySettings"][field].clone();
            }
        }
        if !arr(&v["streamSettings"]["tlsSettings"]["certificates"])
            .iter()
            .all(|c| c["key"].is_null())
        {
            return Err(INVALID);
        }
        if !s(&d["sni"]).is_empty() {
            if !hostname(s(&d["sni"])) {
                return Err(INVALID);
            }
            meta["sni"] = d["sni"].clone();
        }
    } else {
        profiles::configure(&mut v, d, meta, clone)?;
        if !clone {
            if let Some(first) = accounts(old).first() {
                let before = identity(old, first);
                let after = identity(&v, &accounts(&v)[0]);
                if before != after {
                    if let Some(label) = meta["devices"]
                        .as_object_mut()
                        .and_then(|m| m.remove(before))
                    {
                        meta["devices"][after] = label;
                    }
                }
            }
        }
    }
    if !custom && v["protocol"] != "socks" {
        let st = &mut v["streamSettings"];
        if !st.is_object() {
            return Err(INVALID);
        }
        let security = s(&d["security"]);
        st["security"] = json!(security);
        let sni = s(&d["sni"]);
        if !hostname(sni) {
            return Err((400, "请填写有效的服务器名称"));
        }
        meta["sni"] = json!(sni);
        match security {
            "reality" => {
                let dest = s(&d["dest"]);
                if !domain_valid(dest) || !domain_valid(sni) {
                    return Err((400, "请指定有效的 REALITY 目标域名与 SNI"));
                }
                let target_port = port(&d["destPort"]);
                if target_port == 0 {
                    return Err(INVALID);
                }
                let previous = &old["streamSettings"]["realitySettings"];
                let target = format!("{dest}:{target_port}");
                let old_port = if meta["shared"] == true {
                    443
                } else {
                    port(&old["port"])
                };
                let new_port = if d["portMode"] == "shared" {
                    443
                } else {
                    port(&d["port"])
                };
                if clone
                    || old_port != new_port
                    || (previous["target"] != target && previous["dest"] != target)
                {
                    targets::check_target(i, dest, target_port, new_port)?;
                }
                st.as_object_mut().ok_or(INVALID)?.remove("tlsSettings");
                let r = &mut st["realitySettings"];
                if r.is_null() {
                    *r = json!({})
                }
                if !r.is_object() {
                    return Err(INVALID);
                }
                let use_dest = r.get("dest").is_some()
                    || r.get("target").is_none()
                        && i.version
                            .split('.')
                            .next()
                            .and_then(|n| n.parse::<u32>().ok())
                            .is_some_and(|n| n < 25);
                let field = if use_dest { "dest" } else { "target" };
                r.as_object_mut()
                    .unwrap()
                    .remove(if use_dest { "target" } else { "dest" });
                r[field] = json!(target);
                if s(&r["privateKey"]).is_empty() || d["rotate"] == true {
                    r["privateKey"] = json!(key());
                }
                let sid = s(&d["sid"]);
                if sid.len() > 16
                    || sid.len() % 2 != 0
                    || !sid.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Err((400, "Short ID 应为不超过 16 位的偶数长度十六进制字符"));
                }
                let sid = if sid.is_empty() && r["shortIds"][0].as_str() != Some("") {
                    random_sid()
                } else {
                    sid.to_owned()
                };
                for (field, value) in [("serverNames", sni), ("shortIds", &sid)] {
                    if arr(&r[field]).is_empty() {
                        r[field] = json!([value])
                    } else {
                        r[field][0] = json!(value)
                    }
                }
                meta["cert"] = Value::Null;
            }
            "tls" => {
                st.as_object_mut().ok_or(INVALID)?.remove("realitySettings");
                if !s(&d["cert"]).is_empty() {
                    let pair = certs::selected(i, s(&d["cert"]), sni)?;
                    let t = &mut st["tlsSettings"];
                    if t.is_null() {
                        *t = json!({})
                    }
                    if !t.is_object() {
                        return Err(INVALID);
                    }
                    if arr(&t["certificates"]).is_empty() {
                        t["certificates"] = json!([pair]);
                    } else {
                        let c = &mut t["certificates"][0];
                        if !c.is_object() {
                            return Err(INVALID);
                        }
                        c["certificateFile"] = pair["certificateFile"].clone();
                        c["keyFile"] = pair["keyFile"].clone();
                    }
                    meta["cert"] = d["cert"].clone();
                } else if st["tlsSettings"]["certificates"][0].is_null() {
                    return Err((400, "请选择匹配证书，或先申请、导入、生成自签证书"));
                }
                if transport::network(st) == "ws" {
                    st["tlsSettings"]["alpn"] = json!(["http/1.1"]);
                } else if d["alpn"].is_array() {
                    st["tlsSettings"]["alpn"] = d["alpn"].clone();
                } else if transport::network(st) == "xhttp"
                    && transport::network(&old["streamSettings"]) != "xhttp"
                {
                    st["tlsSettings"]["alpn"] = json!(["h2", "http/1.1"]);
                }
            }
            _ => return Err(INVALID),
        }
    }
    if clone {
        v["tag"] = json!(format!("ag-{}", revision()?));
        v["port"] = json!(port(&d["port"]));
        profiles::rotate_accounts(&mut v)?;
        if v["streamSettings"]["security"] == "reality" {
            let r = &mut v["streamSettings"]["realitySettings"];
            if !r.is_object() {
                return Err(INVALID);
            }
            r["privateKey"] = json!(key());
            r["shortIds"] = json!([random_sid()]);
        }
        meta["devices"] = json!({});
    }
    if !v.is_object() || s(&v["protocol"]).is_empty() || port(&v["port"]) == 0 {
        return Err(INVALID);
    }
    n.v = v;
    Ok(())
}
fn device(n: &mut Node, d: &Value, meta: &mut Value) -> Result<()> {
    let field = account_key(&n.v);
    let socks = n.v["protocol"] == "socks";
    let vless = n.v["protocol"] == "vless";
    if !vless && n.v["protocol"] != "vmess" && !(socks && n.v["settings"]["auth"] == "password") {
        return Err(FORMAT);
    }
    let clients = n.v["settings"][field].as_array_mut().ok_or(FORMAT)?;
    let k = d["device"].as_u64().unwrap_or(u64::MAX) as usize;
    let id = revision()?;
    match s(&d["operation"]) {
        "add" => {
            let label = s(&d["label"]).trim();
            if label.is_empty() || label.len() > 100 || clients.len() >= 128 {
                return Err(INVALID);
            }
            let first = clients.first().ok_or(FORMAT)?;
            let mut account = if socks {
                json!({"user":id,"pass":profiles::password()})
            } else {
                json!({"id":id})
            };
            if vless && !s(&first["flow"]).is_empty() {
                account["flow"] = json!(s(&first["flow"]));
            }
            clients.push(account);
            meta["devices"][&id] = json!(label);
        }
        "reset" | "remove" if k < clients.len() => {
            if !clients[k].is_object() {
                return Err(FORMAT);
            }
            if socks && d["operation"] == "reset" {
                clients[k]["pass"] = json!(profiles::password());
                return Ok(());
            }
            let old = s(&clients[k][if socks { "user" } else { "id" }]).to_owned();
            let label = meta["devices"].as_object_mut().and_then(|m| m.remove(&old));
            if d["operation"] == "reset" {
                clients[k]["id"] = json!(id);
                if let Some(l) = label {
                    meta["devices"][&id] = l;
                }
            } else if clients.len() > 1 {
                clients.remove(k);
            } else {
                return Err((409, "请至少保留一个设备，或直接停用节点"));
            }
        }
        _ => return Err(INVALID),
    }
    Ok(())
}
fn share(p: &Plan, n: &mut Node, meta: &mut Value, prev: Option<u16>) -> Result<()> {
    if !shared::ready() {
        return Err(shared::MODULE);
    }
    let v = &mut n.v;
    let st = &mut v["streamSettings"];
    if !st.is_object() || !st["sockopt"].is_null() && !st["sockopt"].is_object() {
        return Err(INVALID);
    }
    if prev.is_none()
        && (st["sockopt"]["acceptProxyProtocol"] == true
            || st["tcpSettings"]["acceptProxyProtocol"] == true
            || st["rawSettings"]["acceptProxyProtocol"] == true
            || st["wsSettings"]["acceptProxyProtocol"] == true
            || st["xhttpSettings"]["acceptProxyProtocol"] == true
            || st["splithttpSettings"]["acceptProxyProtocol"] == true)
    {
        return Err((409, "节点已有 PROXY 协议设置，请保留独立端口"));
    }
    if !matches!(s(&v["listen"]), "" | "::" | "0.0.0.0" | "127.0.0.1") {
        return Err((409, "指定网卡的节点请使用独立端口"));
    }
    shared::names(v, meta)?;
    let local = if let Some(old) = prev {
        old
    } else {
        let ports = reserved_ports();
        let rows = all(p);
        (24443..24543)
            .find(|x| {
                !ports.contains(x)
                    && !rows.iter().any(|other| port(&other.v["port"]) == *x)
                    && available(*x)
            })
            .ok_or(CONFLICT)?
    };
    v["listen"] = json!("127.0.0.1");
    v["port"] = json!(local);
    v["streamSettings"]["sockopt"]["acceptProxyProtocol"] = json!(true);
    meta["shared"] = json!(true);
    meta["publicPort"] = json!(443);
    Ok(())
}

// Upgrade only a running, panel-managed direct listener. Retain UUIDs, tags,
// certificate paths, device names and every unrelated inbound verbatim.
pub(super) fn migrate(i: &Instance) -> Result<Plan> {
    let mut p = i.plan.clone();
    let mut rows = all(&p)
        .into_iter()
        .filter(|n| !n.disabled && port(&n.v["port"]) == 443);
    let mut n = rows.next().ok_or(CONFLICT)?;
    if !i.managed() || !i.active || rows.next().is_some() {
        return Err(CONFLICT);
    }
    let id = n.id();
    let mut meta = n.info(&p).clone();
    if meta["portMode"] == "direct" || !matches!(port(&meta["publicPort"]), 0 | 443) {
        return Err((
            409,
            "节点已指定独立端口或端口映射，请在节点设置中切换到共享 443",
        ));
    }
    if meta.is_null() {
        meta = json!({})
    }
    if !meta.is_object() {
        return Err(UNSAFE);
    }
    if p.files.keys().any(|f| {
        p.json(f).is_ok_and(|v| {
            arr(&v["inbounds"]).iter().any(|x| {
                arr(&x["settings"]["fallbacks"])
                    .iter()
                    .any(|fb| port(&fb["dest"]) == 443)
            })
        })
    }) {
        return Err((409, "已有回落规则引用 443，请先检查关联节点"));
    }
    n.remove(&mut p)?;
    share(&p, &mut n, &mut meta, None)?;
    p.meta["nodes"].as_object_mut().ok_or(UNSAFE)?.remove(&id);
    p.meta["nodes"][n.id()] = meta;
    n.insert(&mut p)?;
    Ok(p)
}

pub fn edit(i: &mut Instance, action: &str, d: &Value) -> Result<Value> {
    let mut p = i.plan.clone();
    let id = s(&d["id"]);
    let clone = d["clone"] == true;
    let new = id.is_empty();
    if (new || clone) && action != "save" {
        return Err(INVALID);
    }
    let mut n = if new {
        let file = p
            .files
            .keys()
            .find(|f| p.json(f).is_ok_and(|v| v["inbounds"].is_array()))
            .or_else(|| p.files.keys().next())
            .ok_or(UNSAFE)?
            .clone();
        Node {
            file,
            index: usize::MAX,
            v: Value::Null,
            disabled: false,
        }
    } else {
        find(&p, id)?
    };
    let old = port(&n.v["port"]);
    let old_listen = n.v["listen"].clone();
    let mut meta = if new { json!({}) } else { n.info(&p).clone() };
    if !meta.is_object() {
        meta = json!({})
    }
    if !new && !clone {
        if matches!(action, "delete" | "toggle") && !n.disabled && !s(&n.v["tag"]).is_empty() {
            for f in p.files.keys() {
                let cfg = p.json(f)?;
                if arr(&cfg["routing"]["rules"])
                    .iter()
                    .any(|r| arr(&r["inboundTag"]).contains(&n.v["tag"]))
                    || arr(&cfg["inbounds"]).iter().any(|x| {
                        arr(&x["settings"]["fallbacks"])
                            .iter()
                            .any(|fb| fb["dest"] == n.v["port"])
                    })
                {
                    return Err((409, "路由或回落规则正在引用该节点，请先处理关联配置"));
                }
            }
        }
        let position = if n.disabled {
            i.plan.meta["disabled"][n.index]["position"]
                .as_u64()
                .unwrap_or(u64::MAX) as usize
        } else {
            n.index
        };
        n.remove(&mut p)?;
        n.index = position;
        p.meta["nodes"].as_object_mut().ok_or(UNSAFE)?.remove(id);
    }
    match action {
        "delete" => return i.commit(p, false),
        "toggle" => {
            n.disabled = !n.disabled;
        }
        "device" => device(&mut n, d, &mut meta)?,
        "save" => build(i, d, &mut n, &mut meta, clone)?,
        _ => return Err(INVALID),
    }
    if clone {
        n.disabled = false;
        n.index = usize::MAX;
    }
    if action == "save" {
        let mode = s(&d["portMode"]);
        if !matches!(mode, "" | "auto" | "shared" | "direct") {
            return Err(INVALID);
        }
        if n.v["protocol"] == "socks"
            && (mode == "shared" || mode != "direct" && port(&n.v["port"]) == 443)
        {
            return Err((400, "SOCKS5 请使用独立端口"));
        }
        let was = meta["shared"] == true;
        let requested = port(&n.v["port"]);
        let auto = mode == "auto" || mode.is_empty();
        let mux = mode == "shared"
            || auto && (requested == 443 && shared::ready() || was && !clone && requested == old);
        if mux {
            if !matches!(port(&d["publicPort"]), 0 | 443) {
                return Err((409, "共享模式的公网端口固定为 443"));
            }
            share(&p, &mut n, &mut meta, (was && !clone).then_some(old))?;
        } else if was {
            if requested == 443 {
                return Err((409, "请先改用其他独立端口，再释放共享 443"));
            }
            if d["inbound"].is_object() && requested == old && n.v["listen"] == "127.0.0.1" {
                return Err((
                    409,
                    "请在入站 JSON 中指定独立端口和监听地址，避免客户端仍指向内部端口",
                ));
            }
            if let Some(sock) = n.v["streamSettings"]["sockopt"].as_object_mut() {
                sock.remove("acceptProxyProtocol");
            }
            meta["shared"] = json!(false);
            if meta["publicPort"] == 443 {
                meta["publicPort"] = Value::Null
            }
        }
        meta["portMode"] = json!(if mode.is_empty() { "auto" } else { mode });
    }
    let num = port(&n.v["port"]);
    let changed = clone
        || new
        || old != num
        || old_listen != n.v["listen"]
        || action == "toggle" && !n.disabled;
    if all(&p)
        .iter()
        .any(|x| x.id() == n.id() || changed && num == port(&x.v["port"]))
    {
        return Err(CONFLICT);
    }
    if changed
        && !n.disabled
        && (new || clone || old != num || action == "toggle")
        && (reserved_ports().contains(&num) || !available(num))
    {
        return Err(CONFLICT);
    }
    p.meta["nodes"][n.id()] = meta;
    n.insert(&mut p)?;
    if serde_json::to_vec(&p.meta).map_err(|_| INVALID)?.len() > LIMIT as usize {
        return Err((413, "停用节点和设备信息过多，请精简配置"));
    }
    i.commit(p, (new || clone || action == "toggle") && !n.disabled)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Plan {
        let row = json!({"tag":"local","protocol":"vless","listen":"127.0.0.1","port":8443,
 "settings":{"clients":[{"id":"00000000-0000-4000-8000-000000000001"}],"decryption":"none"},
 "streamSettings":{"network":"tcp","security":"tls","tlsSettings":{"serverName":"site.example.org"}}});
        Plan {
            bin: "/unused".into(),
            files: BTreeMap::from([(
                "config.json".into(),
                json!({"inbounds":[row],"routing":{"rules":[]},"unknown":1}).to_string(),
            )]),
            meta: json!({"disabled":[],"nodes":{"tag:local":{"host":"2001:db8::7","name":"测试 · A&B","publicPort":443}}}),
        }
    }
    #[test]
    fn ipv6_and_credentials() {
        let p = fixture();
        let n = find(&p, "tag:local").unwrap();
        let uri = link(&n, &p, &json!({})).unwrap();
        assert!(
            uri.contains("@[2001:db8::7]:443?")
                && uri.contains("sni=site.example.org")
                && uri.ends_with("A%26B")
        );
        assert!(!uri.contains("allowInsecure"));
        assert!(link(&n, &p, &json!({"host":"0.0.0.0"})).is_err());
        assert!(link(&n, &p, &json!({"device":12})).is_err());
    }
    #[test]
    fn editing_preserves_other_fields_and_devices() {
        let mut p = fixture();
        let mut n = find(&p, "tag:local").unwrap();
        let before = p.json(&n.file).unwrap();
        n.remove(&mut p).unwrap();
        let mut info = n.info(&p).clone();
        device(
            &mut n,
            &json!({"operation":"add","label":"laptop"}),
            &mut info,
        )
        .unwrap();
        assert_ne!(
            n.v["settings"]["clients"][1]["id"],
            n.v["settings"]["clients"][0]["id"]
        );
        device(&mut n, &json!({"operation":"remove","device":1}), &mut info).unwrap();
        assert!(device(&mut n, &json!({"operation":"remove","device":0}), &mut info).is_err());
        n.insert(&mut p).unwrap();
        assert_eq!(before, p.json(&n.file).unwrap());
    }
    #[test]
    fn unrepresentable_transport_has_no_link() {
        let p = fixture();
        let mut n = find(&p, "tag:local").unwrap();
        n.v["streamSettings"]["network"] = json!("custom");
        assert!(link(&n, &p, &json!({})).is_err());
    }
}

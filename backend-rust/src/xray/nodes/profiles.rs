//! Protocol-specific fields stay out of the certificate and port management paths.
use super::*;
use base64::engine::general_purpose::STANDARD;

pub(super) fn account_key(v: &Value) -> &'static str {
    if v["settings"]["users"].is_array() {
        "users"
    } else if v["protocol"] == "socks" {
        "accounts"
    } else {
        "clients"
    }
}
pub(super) fn accounts(v: &Value) -> &[Value] {
    arr(&v["settings"][account_key(v)])
}
pub(super) fn identity<'a>(v: &Value, c: &'a Value) -> &'a str {
    s(&c[if v["protocol"] == "socks" {
        "user"
    } else {
        "id"
    }])
}

pub(super) fn password() -> String {
    let mut bytes = [0; 18];
    OsRng.fill_bytes(&mut bytes);
    B64.encode(bytes)
}
pub(super) fn fingerprint(meta: &Value) -> Result<&str> {
    match s(&meta["fingerprint"]) {
        "" => Ok("chrome"),
        fp @ ("chrome" | "firefox" | "safari" | "edge") => Ok(fp),
        _ => Err((400, "请选择支持的客户端指纹")),
    }
}

pub(super) fn configure(v: &mut Value, d: &Value, meta: &mut Value, clone: bool) -> Result<()> {
    let proto = d["protocol"].as_str().unwrap_or("vless");
    let new = v.is_null();
    let sec = s(&d["security"]);
    if !matches!(
        (proto, sec),
        ("vless", "reality" | "tls") | ("vmess", "tls") | ("socks", "none")
    ) {
        return Err((400, "协议与安全方式不匹配"));
    }
    if !new && v["protocol"] != proto {
        return Err((409, "请新建节点以切换协议，已有设备和凭据会保留"));
    }
    if new {
        let settings = match proto {
            "socks" => json!({"auth":"password","accounts":[{}],"udp":false}),
            "vmess" => json!({"clients":[{}]}),
            _ => json!({"decryption":"none","clients":[{}]}),
        };
        *v = json!({"tag":format!("ag-{}",revision()?),"protocol":proto,"settings":settings,"streamSettings":{"network":"tcp"}});
    }
    transport::apply(v, d)?;
    if accounts(v).is_empty() || !accounts(v)[0].is_object() {
        return Err(FORMAT);
    }
    let listen = s(&d["listen"])
        .parse::<IpAddr>()
        .map_err(|_| (400, "监听地址需要是 IPv4 或 IPv6 地址"))?;
    v["listen"] = json!(listen.to_string());
    v["port"] = json!(port(&d["port"]));
    if proto == "socks" {
        if v["settings"]["auth"] != "password"
            || !matches!(s(&v["streamSettings"]["security"]), "" | "none")
        {
            return Err(FORMAT);
        }
        if !listen.is_loopback() && d["allowRemote"] != true {
            return Err((400, "SOCKS5 不加密，请确认允许远程访问或改用本机监听"));
        }
        if listen.is_loopback() && s(&d["host"]).parse::<IpAddr>().ok() != Some(listen) {
            return Err((400, "本机 SOCKS5 的连接地址应与监听地址相同"));
        }
        let field = account_key(v);
        let user = s(&d["username"]).trim();
        let pass = s(&d["password"]);
        if user.len() > 255
            || user.chars().any(char::is_control)
            || user.contains(':')
            || pass.len() > 255
            || pass.chars().any(char::is_control)
            || pass == MASK
        {
            return Err((400, "请检查 SOCKS5 账号和密码，长度上限为 255 字节"));
        }
        if !user.is_empty() && accounts(v).iter().skip(1).any(|a| a["user"] == user) {
            return Err((409, "账号已被其他设备使用"));
        }
        let first = &mut v["settings"][field][0];
        if !user.is_empty() {
            first["user"] = json!(user)
        } else if new {
            first["user"] = json!(format!("mp-{}", random_sid()))
        }
        if !pass.is_empty() {
            first["pass"] = json!(pass)
        } else if new {
            first["pass"] = json!(password())
        }
        if s(&first["user"]).is_empty() || s(&first["pass"]).is_empty() {
            return Err(FORMAT);
        }
        return Ok(());
    }
    if !v["streamSettings"].is_object() {
        return Err(FORMAT);
    }
    if new || d["fingerprint"].is_string() {
        meta["fingerprint"] = json!(fingerprint(d)?);
    }
    let field = account_key(v);
    let id = s(&d["uuid"]);
    if !id.is_empty()
        && accounts(v)
            .iter()
            .skip(1)
            .any(|a| s(&a["id"]).eq_ignore_ascii_case(id))
    {
        return Err((409, "UUID 已被其他设备使用"));
    }
    let tcp = transport::network(&v["streamSettings"]) == "tcp";
    let client = &mut v["settings"][field][0];
    if !id.is_empty() && !valid_uuid(id) && id != s(&client["id"]) {
        return Err((400, "请填写有效 UUID 或留空自动生成"));
    }
    if !clone {
        client["id"] = if id.is_empty() {
            json!(revision()?)
        } else {
            json!(id)
        };
    }
    if proto == "vless" && tcp {
        client["flow"] = json!(if d["vision"].as_bool().unwrap_or(new) {
            "xtls-rprx-vision"
        } else {
            ""
        });
    } else if d["vision"] == true {
        return Err((400, "VMess 不支持 Vision"));
    }
    Ok(())
}

pub(super) fn rotate_accounts(v: &mut Value) -> Result<()> {
    let field = account_key(v);
    let socks = v["protocol"] == "socks";
    if let Some(users) = v
        .get_mut("settings")
        .and_then(|a| a.get_mut(field))
        .and_then(Value::as_array_mut)
    {
        for c in users {
            if !c.is_object() {
                return Err(INVALID);
            }
            if socks {
                c["user"] = json!(format!("mp-{}", random_sid()));
                c["pass"] = json!(password());
            } else {
                c["id"] = json!(revision()?);
            }
        }
    }
    Ok(())
}

// Hide SOCKS secrets from ordinary edit and raw JSON views. Match by user,
// not position, so reordering accounts cannot silently swap credentials.
pub(super) fn mask(v: &mut Value) {
    if v["protocol"] != "socks" {
        return;
    }
    for field in ["users", "accounts"] {
        if let Some(items) = v
            .get_mut("settings")
            .and_then(|a| a.get_mut(field))
            .and_then(Value::as_array_mut)
        {
            for item in items {
                if item["pass"].is_string() {
                    item["pass"] = json!(MASK)
                }
            }
        }
    }
}
pub(super) fn restore(v: &mut Value, old: &Value) -> Result<()> {
    if v["protocol"] != "socks" {
        return Ok(());
    }
    for field in ["users", "accounts"] {
        if let Some(items) = v
            .get_mut("settings")
            .and_then(|a| a.get_mut(field))
            .and_then(Value::as_array_mut)
        {
            for item in items {
                if item["pass"] == MASK {
                    let prev = accounts(old)
                        .iter()
                        .find(|u| u["user"] == item["user"] && u["pass"].is_string())
                        .ok_or((400, "账号已变更，请为它填写新密码"))?;
                    item["pass"] = prev["pass"].clone();
                }
            }
        }
    }
    if !s(&v["listen"])
        .parse::<IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
        && (v["settings"]["auth"] != "password"
            || accounts(v).is_empty()
            || accounts(v)
                .iter()
                .any(|c| s(&c["user"]).is_empty() || s(&c["pass"]).is_empty()))
    {
        return Err((400, "远程 SOCKS5 必须设置账号和密码"));
    }
    Ok(())
}

pub(super) fn share(n: &Node, p: &Plan, c: &Value, host: &str, dst: u16) -> Result<String> {
    let v = &n.v;
    let st = &v["streamSettings"];
    let http = transport::read(st)?;
    if n.disabled
        || !transport::compatible(http.network, s(&v["protocol"]), s(&st["security"]))
        || !matches!(s(&st["tcpSettings"]["header"]["type"]), "" | "none")
        || !matches!(s(&st["rawSettings"]["header"]["type"]), "" | "none")
    {
        return Err(FORMAT);
    }
    if v["protocol"] == "socks" {
        if !matches!(s(&st["security"]), "" | "none")
            || v["settings"]["auth"] != "password"
            || s(&c["user"]).is_empty()
            || s(&c["pass"]).is_empty()
        {
            return Err(FORMAT);
        }
        let address = if host.contains(':') {
            format!("[{host}]")
        } else {
            host.to_owned()
        };
        return Ok(format!(
            "socks5://{}:{}@{address}:{dst}",
            enc(s(&c["user"])),
            enc(s(&c["pass"]))
        ));
    }
    if st["security"] != "tls" || s(&c["id"]).is_empty() || port(&c["alterId"]) != 0 {
        return Err(FORMAT);
    }
    let meta = n.info(p);
    let t = &st["tlsSettings"];
    let name = [s(&meta["sni"]), s(&t["serverName"]), host]
        .into_iter()
        .find(|x| !x.is_empty())
        .ok_or(FORMAT)?;
    let data = json!({"v":"2","ps":n.title(p),"add":host,"port":dst.to_string(),
        "id":c["id"],"aid":"0","scy":"auto","net":http.network,"type":if http.mode.is_empty(){"none"}else{http.mode},"host":http.host,"path":http.path,
        "tls":"tls","sni":name,"fp":fingerprint(meta)?,
        "alpn":arr(&t["alpn"]).iter().map(s).collect::<Vec<_>>().join(",")});
    Ok(format!("vmess://{}", STANDARD.encode(data.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(v: Value) -> Node {
        Node {
            file: "fixture".into(),
            index: 0,
            v,
            disabled: false,
        }
    }

    #[test]
    fn valid_presets_and_legacy_vless() {
        let mut v = Value::Null;
        let mut meta = json!({});
        let mut d = json!({"listen":"127.0.0.1","port":8443,"security":"reality"});
        configure(&mut v, &d, &mut meta, false).unwrap();
        assert_eq!(v["protocol"], "vless");
        assert_eq!(accounts(&v)[0]["flow"], "xtls-rprx-vision");
        assert_eq!(meta["fingerprint"], "chrome");
        d["protocol"] = json!("vmess");
        assert!(configure(&mut Value::Null, &d, &mut meta, false).is_err());
        d["security"] = json!("tls");
        assert!(configure(&mut v, &d, &mut meta, false).is_err());
        d["vision"] = json!(true);
        assert!(configure(&mut Value::Null, &d, &mut meta, false).is_err());
        d["protocol"] = json!("socks");
        assert!(configure(&mut Value::Null, &d, &mut meta, false).is_err());
    }

    #[test]
    fn vmess_links_and_devices_use_aead_without_vision() {
        let d = json!({"protocol":"vmess","security":"tls","listen":"127.0.0.1","port":18444,"fingerprint":"firefox"});
        let mut n = node(Value::Null);
        let mut meta =
            json!({"sni":"tls.example.org","host":"2001:db8::1","publicPort":443,"name":"测试"});
        configure(&mut n.v, &d, &mut meta, false).unwrap();
        n.v["streamSettings"]["security"] = json!("tls");
        n.v["streamSettings"]["tlsSettings"] = json!({"alpn":["h2","http/1.1"]});
        assert!(shared::names(&n.v, &meta)
            .unwrap()
            .contains("tls.example.org"));
        device(
            &mut n,
            &json!({"operation":"add","label":"phone"}),
            &mut meta,
        )
        .unwrap();
        let mut p = Plan {
            files: BTreeMap::new(),
            meta: json!({}),
            bin: String::new(),
        };
        p.meta["nodes"][n.id()] = meta;
        let uri = link(&n, &p, &json!({"device":1})).unwrap();
        let data: Value = serde_json::from_slice(
            &STANDARD
                .decode(uri.strip_prefix("vmess://").unwrap())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(data["id"], accounts(&n.v)[1]["id"]);
        assert_ne!(data["id"], accounts(&n.v)[0]["id"]);
        assert!(accounts(&n.v).iter().all(|c| c.get("flow").is_none()));
        assert_eq!(data["port"], "443");
        assert_eq!(data["aid"], "0");
        assert_eq!(data["scy"], "auto");
        assert_eq!(data["fp"], "firefox");
        assert_eq!(data["sni"], "tls.example.org");
        assert_eq!(data["alpn"], "h2,http/1.1");
        n.v["streamSettings"]["security"] = json!("reality");
        assert!(shared::names(&n.v, n.info(&p)).is_err());
        assert!(link(&n, &p, &json!({})).is_err());
    }

    #[test]
    fn socks_credentials_are_private_and_bound_to_the_right_user() {
        let mut n = node(Value::Null);
        let mut meta = json!({});
        let mut d = json!({"protocol":"socks","security":"none","listen":"0.0.0.0","port":1080,"host":"127.0.0.1"});
        assert!(configure(&mut n.v, &d, &mut meta, false).is_err());
        d["listen"] = json!("127.0.0.1");
        n.v = Value::Null;
        configure(&mut n.v, &d, &mut meta, false).unwrap();
        assert_eq!(n.v["settings"]["auth"], "password");
        assert!(!s(&accounts(&n.v)[0]["pass"]).is_empty());
        assert!(shared::names(&n.v, &meta).is_err());
        device(
            &mut n,
            &json!({"operation":"add","label":"local"}),
            &mut meta,
        )
        .unwrap();
        let old = n.v.clone();
        let mut raw = old.clone();
        mask(&mut raw);
        assert!(raw["settings"].get("users").is_none());
        assert!(accounts(&raw).iter().all(|c| c["pass"] == MASK));
        raw["settings"]["accounts"]
            .as_array_mut()
            .unwrap()
            .reverse();
        restore(&mut raw, &old).unwrap();
        assert_eq!(accounts(&raw)[1], accounts(&old)[0]);
        device(&mut n, &json!({"operation":"reset","device":1}), &mut meta).unwrap();
        assert_ne!(accounts(&n.v)[1]["pass"], accounts(&old)[1]["pass"]);
        assert_eq!(accounts(&n.v)[0], accounts(&old)[0]);
        rotate_accounts(&mut n.v).unwrap();
        assert_ne!(accounts(&n.v)[0]["user"], accounts(&old)[0]["user"]);
        assert_ne!(accounts(&n.v)[0]["pass"], accounts(&old)[0]["pass"]);
        let mut modern = json!({"protocol":"socks","settings":{"auth":"password","users":[{"user":"test qr","pass":"p@ss:1"}]}});
        let p = Plan {
            files: BTreeMap::new(),
            meta: json!({}),
            bin: String::new(),
        };
        assert_eq!(
            share(&n, &p, &accounts(&modern)[0], "::1", 1080).unwrap(),
            "socks5://test%20qr:p%40ss%3A1@[::1]:1080"
        );
        mask(&mut modern);
        assert_eq!(accounts(&modern)[0]["pass"], MASK);
        assert!(restore(&mut modern, &old).is_err());
    }
}

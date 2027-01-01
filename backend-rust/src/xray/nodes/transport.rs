//! Only expose transports the editor and both sharing formats can round-trip.
use super::*;

fn canonical(name: &str) -> &str {
    match name {
        "" | "raw" => "tcp",
        "websocket" => "ws",
        "splithttp" => "xhttp",
        other => other,
    }
}
pub(in crate::xray) fn network(st: &Value) -> &str {
    let method = s(&st["method"]);
    let legacy = s(&st["network"]);
    if !method.is_empty() && !legacy.is_empty() && canonical(method) != canonical(legacy) {
        return "custom";
    }
    canonical(if method.is_empty() { legacy } else { method })
}

pub(in crate::xray) fn compatible(net: &str, proto: &str, sec: &str) -> bool {
    match (proto, sec) {
        ("vless", "reality") => matches!(net, "tcp" | "xhttp"),
        ("vless" | "vmess", "tls") => matches!(net, "tcp" | "ws" | "xhttp"),
        ("socks", "" | "none") => net == "tcp",
        _ => false,
    }
}

#[derive(Serialize)]
pub(super) struct Http<'a> {
    pub network: &'a str,
    pub path: &'a str,
    pub host: &'a str,
    pub mode: &'a str,
}
impl<'a> Http<'a> {
    fn parse(net: &'a str, path: &'a str, host: &'a str, mode: &'a str) -> Result<Self> {
        let path = if path.is_empty() { "/" } else { path };
        if !path.starts_with('/')
            || path.len() > 1024
            || path.contains(['#', '?'])
            || path.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err((400, "传输路径应以 / 开头，不能包含空白、查询参数或片段"));
        }
        if !host.is_empty() && !hostname(host) {
            return Err((400, "HTTP Host 请填写域名或 IP，也可留空"));
        }
        let mode = match (net, mode) {
            ("ws", "") => "",
            ("xhttp", "") => "auto",
            ("xhttp", "auto" | "packet-up" | "stream-up" | "stream-one") => mode,
            _ => return Err((400, "请检查 XHTTP 传输模式")),
        };
        Ok(Self {
            network: net,
            path,
            host,
            mode,
        })
    }
}

pub(super) fn read(st: &Value) -> Result<Http<'_>> {
    let net = network(st);
    if net == "tcp" {
        return Ok(Http {
            network: net,
            path: "",
            host: "",
            mode: "",
        });
    }
    let opts = match net {
        "ws" => &st["wsSettings"],
        "xhttp" if st["splithttpSettings"].is_null() => &st["xhttpSettings"],
        "xhttp" if st["xhttpSettings"].is_null() => &st["splithttpSettings"],
        _ => return Err(FORMAT),
    };
    let mut host = s(&opts["host"]);
    if !opts.is_null() {
        for (key, val) in opts.as_object().ok_or(FORMAT)? {
            match key.as_str() {
                "host" | "path" if val.is_string() => {}
                "mode" if net == "xhttp" && val.is_string() => {}
                "heartbeatPeriod" if net == "ws" && val.is_u64() => {}
                "acceptProxyProtocol" if val.is_boolean() => {}
                "headers" if net == "ws" => {
                    for (name, value) in val.as_object().ok_or(FORMAT)? {
                        if !name.eq_ignore_ascii_case("host") || (!host.is_empty() && value != host)
                        {
                            return Err(FORMAT);
                        }
                        host = value.as_str().ok_or(FORMAT)?;
                    }
                }
                _ => return Err(FORMAT),
            }
        }
    }
    Http::parse(net, s(&opts["path"]), host, s(&opts["mode"])).map_err(|_| FORMAT)
}

// Preserve the spelling used by an existing config. New inbounds use the
// network alias understood by both older and current Xray cores.
pub(super) fn apply(v: &mut Value, d: &Value) -> Result<()> {
    let prev = network(&v["streamSettings"]);
    if !matches!(prev, "tcp" | "ws" | "xhttp") {
        return Err(FORMAT);
    }
    let net = match d.get("network") {
        None if prev == "tcp" => "tcp",
        Some(Value::String(name)) if matches!(name.as_str(), "tcp" | "ws" | "xhttp") => name,
        _ => return Err((400, "请选择 TCP、WebSocket 或 XHTTP")),
    };
    if !compatible(net, s(&v["protocol"]), s(&d["security"])) {
        return Err((400, "当前协议与传输方式不兼容，WebSocket 需要 TLS"));
    }
    if net == "tcp" && prev == "tcp" {
        return Ok(());
    }
    let changed = prev != net;
    let field = account_key(v);
    let st = &v["streamSettings"];
    read(st)?;
    let old_opts = match prev {
        "ws" => &st["wsSettings"],
        "xhttp" if st["xhttpSettings"].is_null() => &st["splithttpSettings"],
        "xhttp" => &st["xhttpSettings"],
        _ => &Value::Null,
    };
    if changed
        && (old_opts["acceptProxyProtocol"] == true
            || st["rawSettings"]["acceptProxyProtocol"] == true
            || st["tcpSettings"]["acceptProxyProtocol"] == true
            || !matches!(s(&st["rawSettings"]["header"]["type"]), "" | "none")
            || !matches!(s(&st["tcpSettings"]["header"]["type"]), "" | "none"))
    {
        return Err((409, "已有自定义传输设置，请在高级 JSON 中切换"));
    }
    let st = &mut v["streamSettings"];
    let obj = st.as_object_mut().ok_or(FORMAT)?;
    if changed {
        for key in [
            "rawSettings",
            "tcpSettings",
            "wsSettings",
            "xhttpSettings",
            "splithttpSettings",
        ] {
            obj.remove(key);
        }
        if obj.contains_key("method") {
            obj.remove("network");
            obj.insert(
                "method".into(),
                json!(match net {
                    "ws" => "websocket",
                    "tcp" => "raw",
                    _ => net,
                }),
            );
        } else {
            obj.insert("network".into(), json!(net));
        }
    }
    if net == "tcp" {
        return Ok(());
    }
    if d["vision"] == true {
        return Err((400, "Vision 仅适用于 VLESS + TCP"));
    }
    let http = Http::parse(net, s(&d["path"]), s(&d["httpHost"]), s(&d["mode"]))?;
    let key = if net == "ws" {
        "wsSettings"
    } else if obj.contains_key("splithttpSettings") {
        "splithttpSettings"
    } else {
        "xhttpSettings"
    };
    let opts = &mut st[key];
    if opts.is_null() {
        *opts = json!({})
    }
    let o = opts.as_object_mut().ok_or(FORMAT)?;
    o.insert("path".into(), json!(http.path));
    if net == "xhttp" {
        o.insert("mode".into(), json!(http.mode));
    }
    // A legacy Host header is round-tripped through the dedicated host field.
    o.remove("headers");
    if http.host.is_empty() {
        o.remove("host");
    } else {
        o.insert("host".into(), json!(http.host));
    }
    if let Some(users) = v
        .get_mut("settings")
        .and_then(|s| s.get_mut(field))
        .and_then(Value::as_array_mut)
    {
        for user in users {
            user.as_object_mut().ok_or(FORMAT)?.remove("flow");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD;

    fn sample(proto: &str) -> Node {
        let v = json!({"tag":"sample","protocol":proto,"port":8443,
           "settings":{"decryption":"none","clients":[{"id":"a","flow":"xtls-rprx-vision"},{"id":"b","flow":"xtls-rprx-vision"}]},
           "streamSettings":{"security":"tls","network":"tcp","tlsSettings":{"serverName":"node.example.org"}}});
        Node {
            file: "sample".into(),
            index: 0,
            v,
            disabled: false,
        }
    }
    fn plan() -> Plan {
        Plan {
            files: BTreeMap::new(),
            meta: json!({"nodes":{"tag:sample":{"host":"server.example.org"}}}),
            bin: String::new(),
        }
    }
    #[test]
    fn transport_change_clears_incompatible_settings_for_every_device() {
        let mut n = sample("vless");
        apply(&mut n.v,&json!({"network":"xhttp","path":"/app/a&b","httpHost":"node.example.org","security":"tls","mode":"stream-up"})).unwrap();
        assert!(accounts(&n.v).iter().all(|c| c.get("flow").is_none()));
        let uri = link(&n, &plan(), &json!({"device":1})).unwrap();
        assert!(
            uri.contains("type=xhttp")
                && uri.contains("host=node.example.org")
                && uri.contains("path=%2Fapp%2Fa%26b")
                && uri.contains("mode=stream-up")
                && !uri.contains("flow=")
        );
        assert!(shared::names(&n.v, &json!({})).is_ok());
        apply(
            &mut n.v,
            &json!({"network":"ws","path":"/ws","security":"tls"}),
        )
        .unwrap();
        assert!(n.v["streamSettings"]["xhttpSettings"].is_null());
        let uri = link(&n, &plan(), &json!({})).unwrap();
        assert!(uri.contains("type=ws") && uri.contains("path=%2Fws") && !uri.contains("mode="));
        apply(&mut n.v, &json!({"network":"tcp","security":"reality"})).unwrap();
        assert!(n.v["streamSettings"]["wsSettings"].is_null());
        assert_eq!(n.v["streamSettings"]["network"], "tcp");
        assert_eq!(accounts(&n.v)[1]["id"], "b");
    }

    #[test]
    fn compatibility_and_invalid_fields() {
        for rejection in [
            json!({"security":"reality","network":"ws"}),
            json!({"security":"tls","network":"ws","vision":true}),
            json!({"security":"tls","network":"xhttp","path":"invalid"}),
            json!({"security":"tls","network":"xhttp","mode":"bad"}),
            json!({"security":"tls","network":"ws","httpHost":"example.org\r\nOther: value"}),
            json!({"security":"tls","network":"bogus"}),
        ] {
            assert!(apply(&mut sample("vless").v, &rejection).is_err());
        }
        assert!(!compatible("ws", "socks", "none"));
        assert!(compatible("xhttp", "vless", "reality"));
        assert!(!compatible("xhttp", "vmess", "reality"));
        assert!(
            read(&json!({"network":"ws","wsSettings":{"headers":{"Other":"custom"}}})).is_err()
        );
        assert!(
            read(&json!({"network":"xhttp","xhttpSettings":{"extra":{"headers":{}}}})).is_err()
        );
        assert!(read(&json!({"method":"xhttp","network":"ws"})).is_err());
    }

    #[test]
    fn legacy_and_current_transports_round_trip_vmess_links() {
        let mut n = sample("vmess");
        n.v["streamSettings"] = json!({"security":"tls","method":"websocket","wsSettings":{"headers":{"Host":"old.example.org"},"path":"/old","heartbeatPeriod":35}});
        let http = read(&n.v["streamSettings"]).unwrap();
        assert_eq!(http.host, "old.example.org");
        assert_eq!(http.network, "ws");
        for net in ["ws", "xhttp"] {
            apply(&mut n.v,&json!({"network":net,"security":"tls","path":"/test","httpHost":"new.example.org"})).unwrap();
            let st = &n.v["streamSettings"];
            assert!(st.get("network").is_none());
            if net == "ws" {
                assert_eq!(st["wsSettings"]["heartbeatPeriod"], 35)
            }
            let uri = link(&n, &plan(), &json!({})).unwrap();
            let data: Value = serde_json::from_slice(
                &STANDARD
                    .decode(uri.strip_prefix("vmess://").unwrap())
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(data["net"], net);
            assert_eq!(data["host"], "new.example.org");
            assert_eq!(data["path"], "/test");
            assert_eq!(data["type"], if net == "xhttp" { "auto" } else { "none" });
        }
    }
}

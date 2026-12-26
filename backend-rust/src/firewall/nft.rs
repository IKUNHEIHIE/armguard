use super::*;

pub(super) fn parse_ports_spec(raw: &str) -> Result<String> {
    let s = raw.trim().replace('，', ",");
    if s.eq_ignore_ascii_case("all") {
        return Ok("all".into());
    }
    if s.is_empty() || s.len() > 200 {
        return Err((400, "请输入端口（如 80、80,443 或 8000-8100）"));
    }
    let mut parts = Vec::new();
    for seg in s.split(',') {
        let seg = seg.trim();
        if seg.is_empty() {
            continue;
        }
        if let Some((a, b)) = seg.split_once('-') {
            let start: u16 = a.trim().parse().map_err(|_| (400, "端口范围格式无效"))?;
            let end: u16 = b.trim().parse().map_err(|_| (400, "端口范围格式无效"))?;
            if start == 0 || end == 0 || start >= end {
                return Err((400, "端口范围需为 1-65535 且起始端口小于结束端口"));
            }
            parts.push(format!("{start}-{end}"));
        } else {
            let port: u16 = seg
                .parse()
                .map_err(|_| (400, "端口号需为 1 至 65535 的整数"))?;
            if port == 0 {
                return Err((400, "端口号需为 1 至 65535 的整数"));
            }
            parts.push(port.to_string());
        }
    }
    if parts.is_empty() || parts.len() > 24 {
        return Err((400, "请填写 1 至 24 个端口或端口范围"));
    }
    Ok(parts.join(","))
}

fn validate_cidr_or_ip(token: &str) -> Result<(bool, String)> {
    if let Some((ip_str, prefix_str)) = token.split_once('/') {
        let ip: IpAddr = ip_str
            .trim()
            .parse()
            .map_err(|_| (400, "来源 IP 或 CIDR 网段格式无效"))?;
        let prefix: u8 = prefix_str
            .trim()
            .parse()
            .map_err(|_| (400, "CIDR 子网掩码无效"))?;
        let max = if ip.is_ipv4() { 32 } else { 128 };
        if prefix > max {
            return Err((400, "CIDR 前缀长度超出范围"));
        }
        Ok((ip.is_ipv4(), format!("{ip}/{prefix}")))
    } else {
        let ip: IpAddr = token
            .trim()
            .parse()
            .map_err(|_| (400, "来源 IP 地址格式无效，支持 IPv4、IPv6 或 CIDR"))?;
        Ok((ip.is_ipv4(), ip.to_string()))
    }
}

pub(super) fn parse_source_spec(raw: &str) -> Result<String> {
    let s = raw.trim().replace('，', ",");
    if s.is_empty() || s.eq_ignore_ascii_case("all") {
        return Ok("all".into());
    }
    let mut clean = Vec::new();
    for seg in s.split(',') {
        let seg = seg.trim();
        if seg.is_empty() {
            continue;
        }
        let (_, norm) = validate_cidr_or_ip(seg)?;
        if !clean.contains(&norm) {
            clean.push(norm);
        }
    }
    if clean.is_empty() || clean.len() > 16 {
        return Err((400, "指定 IP 最多支持 16 个地址或网段"));
    }
    Ok(clean.join(","))
}

fn render_port_rule_lines(r: &PortRule) -> Vec<String> {
    let mut lines = Vec::new();
    let verdict = if r.strategy == "allow" {
        "accept"
    } else {
        "drop"
    };
    let protos: Vec<&str> = match r.protocol.as_str() {
        "tcp" => vec!["tcp"],
        "udp" => vec!["udp"],
        _ => vec!["tcp", "udp"],
    };
    let port_expr = if r.ports == "all" {
        String::new()
    } else if r.ports.contains(',') {
        format!("dport {{ {} }} ", r.ports.replace(',', ", "))
    } else {
        format!("dport {} ", r.ports)
    };

    let addr_field = if r.direction == "out" {
        "daddr"
    } else {
        "saddr"
    };

    if r.source == "all" {
        if r.ports == "all" {
            lines.push(format!("        {verdict}"));
        } else {
            for p in &protos {
                lines.push(format!("        {p} {port_expr}{verdict}"));
            }
        }
    } else {
        let mut v4 = Vec::new();
        let mut v6 = Vec::new();
        for tok in r.source.split(',') {
            if let Ok((is_v4, norm)) = validate_cidr_or_ip(tok) {
                if is_v4 {
                    v4.push(norm);
                } else {
                    v6.push(norm);
                }
            }
        }
        let emit = |lines: &mut Vec<String>, family: &str, addrs: &[String]| {
            if addrs.is_empty() {
                return;
            }
            let addr_expr = if addrs.len() == 1 {
                format!("{family} {addr_field} {} ", addrs[0])
            } else {
                format!("{family} {addr_field} {{ {} }} ", addrs.join(", "))
            };
            if r.ports == "all" {
                lines.push(format!("        {addr_expr}{verdict}"));
            } else {
                for p in &protos {
                    lines.push(format!("        {addr_expr}{p} {port_expr}{verdict}"));
                }
            }
        };
        emit(&mut lines, "ip", &v4);
        emit(&mut lines, "ip6", &v6);
    }
    lines
}

pub(super) fn render_nft_script(state: &FirewallState) -> String {
    let mut out = String::from("#!/usr/sbin/nft -f\n# Managed by ArmGuard\n");

    // Always recreate our dedicated tables atomically without touching Docker tables.
    out.push_str("table inet armguard_fw\ndelete table inet armguard_fw\n");
    out.push_str("table ip armguard_nat\ndelete table ip armguard_nat\n");
    if state.enabled || state.block_ping {
        out.push_str("table inet armguard_fw {\n");
        let input_policy = if state.enabled { "drop" } else { "accept" };
        out.push_str(&format!(
            "    chain input {{\n        type filter hook input priority 0; policy {input_policy};\n"
        ));
        if state.enabled {
            out.push_str("        iif \"lo\" accept\n");
            out.push_str("        ct state established,related accept\n");
            out.push_str("        ct state invalid drop\n");
            out.push_str("        icmp type { destination-unreachable, time-exceeded } accept\n");
            out.push_str("        icmpv6 type { nd-router-advert, nd-neighbor-solicit, nd-neighbor-advert, destination-unreachable, packet-too-big, time-exceeded } accept\n");
        }
        if state.block_ping {
            out.push_str("        icmp type echo-request drop\n");
            out.push_str("        icmpv6 type echo-request drop\n");
        } else if state.enabled {
            out.push_str("        icmp type echo-request accept\n");
            out.push_str("        icmpv6 type echo-request accept\n");
        }
        if state.enabled {
            // Inbound deny rules take precedence over allow rules
            for r in state
                .rules
                .iter()
                .filter(|r| r.direction == "in" && r.strategy == "deny")
            {
                for line in render_port_rule_lines(r) {
                    out.push_str(&line);
                    out.push('\n');
                }
            }
            // Automatically allow inbound ports configured for port forwarding
            for f in &state.forwards {
                let protos: &[&str] = match f.protocol.as_str() {
                    "tcp" => &["tcp"],
                    "udp" => &["udp"],
                    _ => &["tcp", "udp"],
                };
                if f.dst_ip.is_empty() || f.dst_ip == "127.0.0.1" {
                    for p in protos {
                        out.push_str(&format!(
                            "        ct status dnat ct original proto-dst {} {p} dport {} accept\n",
                            f.src_port, f.dst_port
                        ));
                    }
                }
            }
            for r in state
                .rules
                .iter()
                .filter(|r| r.direction == "in" && r.strategy == "allow")
            {
                for line in render_port_rule_lines(r) {
                    out.push_str(&line);
                    out.push('\n');
                }
            }
        }
        out.push_str("    }\n");

        if state.enabled {
            out.push_str(
                "    chain output {\n        type filter hook output priority 0; policy accept;\n",
            );
            for r in state
                .rules
                .iter()
                .filter(|r| r.direction == "out" && r.strategy == "deny")
            {
                for line in render_port_rule_lines(r) {
                    out.push_str(&line);
                    out.push('\n');
                }
            }
            for r in state
                .rules
                .iter()
                .filter(|r| r.direction == "out" && r.strategy == "allow")
            {
                for line in render_port_rule_lines(r) {
                    out.push_str(&line);
                    out.push('\n');
                }
            }
            out.push_str("    }\n");
        }
        out.push_str("}\n");
    }

    if !state.forwards.is_empty() {
        out.push_str("table ip armguard_nat {\n");
        out.push_str("    chain prerouting {\n        type nat hook prerouting priority dstnat; policy accept;\n");
        for f in &state.forwards {
            let protos: &[&str] = match f.protocol.as_str() {
                "tcp" => &["tcp"],
                "udp" => &["udp"],
                _ => &["tcp", "udp"],
            };
            let local = f.dst_ip.is_empty() || f.dst_ip == "127.0.0.1";
            for p in protos {
                if local {
                    out.push_str(&format!(
                        "        {p} dport {} redirect to :{}\n",
                        f.src_port, f.dst_port
                    ));
                } else {
                    out.push_str(&format!(
                        "        {p} dport {} dnat to {}:{}\n",
                        f.src_port, f.dst_ip, f.dst_port
                    ));
                }
            }
        }
        out.push_str("    }\n");
        out.push_str("    chain postrouting {\n        type nat hook postrouting priority srcnat; policy accept;\n");
        for f in &state.forwards {
            let local = f.dst_ip.is_empty() || f.dst_ip == "127.0.0.1";
            if !local {
                let protos: &[&str] = match f.protocol.as_str() {
                    "tcp" => &["tcp"],
                    "udp" => &["udp"],
                    _ => &["tcp", "udp"],
                };
                for p in protos {
                    out.push_str(&format!(
                        "        ct status dnat ip daddr {} {p} dport {} masquerade\n",
                        f.dst_ip, f.dst_port
                    ));
                }
            }
        }
        out.push_str("    }\n");
        out.push_str("}\n");
    }

    out
}

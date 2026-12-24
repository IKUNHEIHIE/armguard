//! System firewall (port rules, ICMP ping block, and NAT port forwarding) backed by nftables.
//! Uses dedicated tables (`inet armguard_fw` and `ip armguard_nat`) so Docker rules are never disturbed.
use super::{failure, run, text, Result, BAD};
use crate::protocol::Admin;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    net::IpAddr,
    os::unix::fs::PermissionsExt,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const STATE_FILE: &str = "/etc/armguard-v1/firewall.json";
const NFT_FILE: &str = "/etc/armguard-v1/firewall.nft";
const UNIT_FILE: &str = "/etc/systemd/system/armguard-firewall.service";
const SYSCTL_FWD: &str = "/etc/sysctl.d/99-armguard-forward.conf";
const MAX_RULES: usize = 256;
const MAX_FORWARDS: usize = 64;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PortRule {
    pub id: String,
    pub protocol: String,  // "tcp" | "udp" | "tcp/udp"
    pub ports: String,     // "22", "80,443", "80,88,90-99", or "all" (for IP-only rules)
    pub source: String,    // "all" or comma-separated IPs/CIDRs
    pub strategy: String,  // "allow" | "deny"
    pub direction: String, // "in" | "out"
    #[serde(default)]
    pub remark: String,
    #[serde(default)]
    pub created_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ForwardRule {
    pub id: String,
    pub protocol: String, // "tcp" | "udp" | "tcp/udp"
    pub src_port: u16,
    pub dst_ip: String, // "127.0.0.1" for local, or remote IPv4
    pub dst_port: u16,
    #[serde(default)]
    pub remark: String,
    #[serde(default)]
    pub created_at: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FirewallState {
    pub enabled: bool,
    pub block_ping: bool,
    #[serde(default)]
    pub rules: Vec<PortRule>,
    #[serde(default)]
    pub forwards: Vec<ForwardRule>,
}

pub(super) fn handle(r: Admin) -> Result<Value> {
    match r.name.as_str() {
        "read" => read_status(),
        "install" => install_nftables(),
        "toggle" => toggle_firewall(&r.target, r.content.as_deref().unwrap_or("")),
        "ping" => toggle_ping(&r.target),
        "rule_save" => save_rule(r.content.as_deref().unwrap_or("")),
        "rule_delete" => delete_rules(r.content.as_deref().unwrap_or("")),
        "sync" => sync_firewall(),
        "forward_save" => save_forward(r.content.as_deref().unwrap_or("")),
        "forward_delete" => delete_forward(&r.target),
        _ => Err(BAD),
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn new_id() -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("fw{:x}", ts)
}

fn nft_installed() -> bool {
    Path::new("/usr/sbin/nft").is_file() || Path::new("/sbin/nft").is_file()
}

fn nft_bin() -> &'static str {
    if Path::new("/usr/sbin/nft").is_file() {
        "/usr/sbin/nft"
    } else {
        "/sbin/nft"
    }
}

pub(super) fn detect_ssh_port() -> u16 {
    if let Some(out) = text("/usr/sbin/sshd", &["-T"]) {
        for line in out.lines() {
            if let Some(port_str) = line.strip_prefix("port ") {
                if let Ok(p) = port_str.trim().parse::<u16>() {
                    if p > 0 {
                        return p;
                    }
                }
            }
        }
    }
    22
}

fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(failure)?;
    }
    let name = path.file_name().and_then(|s| s.to_str()).ok_or(BAD)?;
    let tmp = path
        .parent()
        .ok_or(BAD)?
        .join(format!(".{name}.ag-tmp-{}", std::process::id()));
    let res = (|| -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.set_permissions(fs::Permissions::from_mode(mode))?;
        f.sync_all()?;
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res.map_err(failure)
}

fn load_state() -> FirewallState {
    fs::read_to_string(STATE_FILE)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_state(state: &FirewallState) -> Result<()> {
    let data = serde_json::to_vec_pretty(state).map_err(|_| BAD)?;
    write_atomic(Path::new(STATE_FILE), &data, 0o600)
}

fn run_privileged(unit: &str, args: &[&str]) -> bool {
    let mut full = vec![
        "--quiet",
        "--wait",
        "--collect",
        "--property=RuntimeMaxSec=180",
    ];
    let unit_arg = format!("--unit={unit}");
    full.push(&unit_arg);
    full.extend_from_slice(args);
    run("/usr/bin/systemd-run", &full)
}

fn install_nftables() -> Result<Value> {
    if !nft_installed() {
        let ok = run_privileged(
            "armguard-fw-install",
            &[
                "/bin/bash",
                "-c",
                "DEBIAN_FRONTEND=noninteractive apt-get -o Acquire::Retries=1 update && DEBIAN_FRONTEND=noninteractive apt-get -o DPkg::Lock::Timeout=60 -y --no-install-recommends install nftables",
            ],
        );
        if !ok || !nft_installed() {
            return Err((500, "安装 nftables 失败，请检查软件源和网络连接"));
        }
    }
    read_status()
}

fn parse_ports_spec(raw: &str) -> Result<String> {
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
            let port: u16 = seg.parse().map_err(|_| (400, "端口号需为 1 至 65535 的整数"))?;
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

fn parse_source_spec(raw: &str) -> Result<String> {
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

fn render_nft_script(state: &FirewallState) -> String {
    let mut out = String::from("#!/usr/sbin/nft -f\n# Managed by ArmGuard\n");

    // Always recreate our dedicated tables atomically without touching Docker tables.
    if state.enabled || state.block_ping {
        out.push_str("table inet armguard_fw\ndelete table inet armguard_fw\n");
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
                for p in protos {
                    out.push_str(&format!("        {p} dport {} accept\n", f.src_port));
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
            out.push_str("    chain output {\n        type filter hook output priority 0; policy accept;\n");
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
        out.push_str("table ip armguard_nat\ndelete table ip armguard_nat\n");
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
                        "        ip daddr {} {p} dport {} masquerade\n",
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

fn ensure_boot_unit(active: bool) -> Result<()> {
    let unit_content = format!(
        "[Unit]\nDescription=ArmGuard System Firewall\nAfter=network-pre.target\nBefore=network.target\n\n[Service]\nType=oneshot\nRemainAfterExit=yes\nExecStart={} -f {NFT_FILE}\n\n[Install]\nWantedBy=multi-user.target\n",
        nft_bin()
    );
    write_atomic(Path::new(UNIT_FILE), unit_content.as_bytes(), 0o644)?;
    let _ = run("/usr/bin/systemctl", &["daemon-reload"]);
    let op = if active { "enable" } else { "disable" };
    let _ = run(
        "/usr/bin/systemctl",
        &[op, "armguard-firewall.service"],
    );
    Ok(())
}

fn apply_state(state: &FirewallState) -> Result<()> {
    if !nft_installed() {
        return Err((
            409,
            "系统尚未安装 nftables，请先点击「安装防火墙组件」",
        ));
    }

    // Enable IPv4 forwarding if any remote port forward exists
    let has_remote_fwd = state
        .forwards
        .iter()
        .any(|f| !f.dst_ip.is_empty() && f.dst_ip != "127.0.0.1");
    if has_remote_fwd {
        write_atomic(
            Path::new(SYSCTL_FWD),
            b"# Managed by ArmGuard port forwarding\nnet.ipv4.ip_forward = 1\n",
            0o644,
        )?;
        let _ = run_privileged(
            "armguard-fw-sysctl",
            &["/usr/sbin/sysctl", "-p", SYSCTL_FWD],
        );
    }

    let script = render_nft_script(state);
    write_atomic(Path::new(NFT_FILE), script.as_bytes(), 0o600)?;

    // Build shell command to cleanly remove inactive tables and load active ones
    let mut cmds = Vec::new();
    let nft = nft_bin();
    if !state.enabled && !state.block_ping {
        cmds.push(format!("{nft} delete table inet armguard_fw 2>/dev/null || true"));
    }
    if state.forwards.is_empty() {
        cmds.push(format!("{nft} delete table ip armguard_nat 2>/dev/null || true"));
    }
    if state.enabled || state.block_ping || !state.forwards.is_empty() {
        cmds.push(format!("{nft} -f {NFT_FILE}"));
    }
    let joined = cmds.join("; ");
    if !run_privileged("armguard-fw-apply", &["/bin/bash", "-c", &joined]) {
        return Err((500, "应用防火墙规则失败，请检查 nftables 服务和规则格式"));
    }
    ensure_boot_unit(state.enabled || state.block_ping || !state.forwards.is_empty())?;
    save_state(state)
}

fn parse_nginx_listen_ports(conf: &str) -> Vec<u16> {
    let mut ports = Vec::new();
    for line in conf.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        let Some(rest) = trimmed.strip_prefix("listen") else {
            continue;
        };
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let Some(addr) = rest.split_whitespace().next() else {
            continue;
        };
        let addr = addr.trim_end_matches(';');
        if addr.starts_with("127.") || addr.starts_with("[::1]") || addr.starts_with("unix:") {
            continue;
        }
        let port_str = addr.rsplit(':').next().unwrap_or(addr);
        if let Ok(port) = port_str.parse::<u16>() {
            if port > 0 && !ports.contains(&port) {
                ports.push(port);
            }
        }
    }
    ports
}

fn detect_panel_entry_port() -> Option<u16> {
    let data = fs::read_to_string("/etc/nginx/armguard/panel-entry.conf").ok()?;
    let header = data.lines().next()?.strip_prefix("# armguard-entry ")?;
    let v: Value = serde_json::from_str(header).ok()?;
    let p = v.get("port")?.as_u64()? as u16;
    (p > 0).then_some(p)
}

fn detect_armguard_http_port() -> u16 {
    text(
        "/usr/bin/systemctl",
        &[
            "show",
            "armguard-v1.service",
            "--property=Environment",
            "--value",
        ],
    )
    .and_then(|env| {
        env.split_whitespace()
            .find_map(|s| s.strip_prefix("ARMGUARD_PORT=")?.parse::<u16>().ok())
    })
    .filter(|p| *p > 0)
    .unwrap_or(18089)
}

fn detect_armguard_https_port() -> Option<u16> {
    text(
        "/usr/bin/systemctl",
        &[
            "show",
            "armguard-v1.service",
            "--property=Environment",
            "--value",
        ],
    )
    .and_then(|env| {
        env.split_whitespace()
            .find_map(|s| s.strip_prefix("ARMGUARD_HTTPS_PORT=")?.parse::<u16>().ok())
    })
    .filter(|p| *p > 0)
}

fn detect_panel_ports(client_port: Option<u16>) -> Vec<(u16, String)> {
    let mut found: Vec<(u16, String)> = Vec::new();
    let mut push_unique = |port: u16, note: &str| {
        if port > 0 && !found.iter().any(|(p, _)| *p == port) {
            found.push((port, note.to_owned()));
        }
    };

    if let Some(p) = client_port {
        push_unique(p, "ArmGuard 当前面板端口（自动保护）");
    }
    if let Some(p) = detect_armguard_https_port() {
        push_unique(p, "ArmGuard HTTPS 面板端口（自动保护）");
    }
    if let Some(p) = detect_panel_entry_port() {
        push_unique(p, "ArmGuard 自定义面板入口（自动保护）");
    }
    if super::active("nginx.service") {
        for dir in [
            "/etc/nginx/sites-enabled",
            "/etc/nginx/conf.d",
            "/etc/nginx/armguard",
        ] {
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    if let Ok(content) = fs::read_to_string(entry.path()) {
                        for p in parse_nginx_listen_ports(&content) {
                            let label = match p {
                                80 => "HTTP 网站服务（自动保护）",
                                443 => "HTTPS 网站与面板（自动保护）",
                                _ => "Nginx 面板/站点端口（自动保护）",
                            };
                            push_unique(p, label);
                        }
                    }
                }
            }
        }
        push_unique(80, "HTTP 网站服务（自动保护）");
        push_unique(443, "HTTPS 网站与面板（自动保护）");
    } else {
        let panel_port = detect_armguard_http_port();
        push_unique(panel_port, "ArmGuard 面板服务端口（自动保护）");
    }
    found
}

fn seed_essential_rules(state: &mut FirewallState, client_port: Option<u16>) {
    let ssh_port = detect_ssh_port();
    let now = now_unix();
    let has_port = |rules: &[PortRule], port: &str| {
        rules.iter().any(|r| {
            r.direction == "in"
                && r.strategy == "allow"
                && r.source == "all"
                && (r.protocol == "tcp" || r.protocol == "tcp/udp")
                && r.ports.split(',').any(|p| p == port)
        })
    };
    let ssh_str = ssh_port.to_string();
    if !has_port(&state.rules, &ssh_str) {
        state.rules.insert(
            0,
            PortRule {
                id: format!("{}-ssh", new_id()),
                protocol: "tcp".into(),
                ports: ssh_str,
                source: "all".into(),
                strategy: "allow".into(),
                direction: "in".into(),
                remark: "SSH 远程连接（自动保护）".into(),
                created_at: now,
            },
        );
    }
    for (p, note) in detect_panel_ports(client_port) {
        let p_str = p.to_string();
        if !has_port(&state.rules, &p_str) {
            state.rules.push(PortRule {
                id: format!("{}-{p}", new_id()),
                protocol: "tcp".into(),
                ports: p_str,
                source: "all".into(),
                strategy: "allow".into(),
                direction: "in".into(),
                remark: note,
                created_at: now,
            });
        }
    }
}

pub(crate) fn ensure_port_allowed(port: u16, remark: &str) {
    let mut state = load_state();
    if !state.enabled || !nft_installed() || port == 0 {
        return;
    }
    let p_str = port.to_string();
    let already = state.rules.iter().any(|r| {
        r.direction == "in"
            && r.strategy == "allow"
            && r.source == "all"
            && (r.protocol == "tcp" || r.protocol == "tcp/udp")
            && r.ports.split(',').any(|p| p == p_str)
    });
    if !already {
        state.rules.insert(
            0,
            PortRule {
                id: format!("{}-{port}", new_id()),
                protocol: "tcp".into(),
                ports: p_str,
                source: "all".into(),
                strategy: "allow".into(),
                direction: "in".into(),
                remark: remark.into(),
                created_at: now_unix(),
            },
        );
        let _ = apply_state(&state);
    }
}

pub(super) fn ensure_ssh_port_allowed(port: u16) {
    ensure_port_allowed(port, "SSH 端口（自动放行）");
}

fn read_status() -> Result<Value> {
    let state = load_state();
    let mut panel_ports: Vec<u16> = detect_panel_ports(None)
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    panel_ports.sort_unstable();
    panel_ports.dedup();
    Ok(json!({
        "installed": nft_installed(),
        "enabled": state.enabled,
        "block_ping": state.block_ping,
        "ssh_port": detect_ssh_port(),
        "panel_ports": panel_ports,
        "rules": state.rules,
        "forwards": state.forwards,
    }))
}

fn toggle_firewall(mode: &str, raw: &str) -> Result<Value> {
    let enable = match mode {
        "on" => true,
        "off" => false,
        _ => return Err(BAD),
    };
    let client_port = serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v.get("client_port")?.as_u64())
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0);
    if enable && !nft_installed() {
        install_nftables()?;
    }
    let mut state = load_state();
    state.enabled = enable;
    if enable {
        seed_essential_rules(&mut state, client_port);
    }
    apply_state(&state)?;
    read_status()
}

fn toggle_ping(mode: &str) -> Result<Value> {
    let block = match mode {
        "on" => true,
        "off" => false,
        _ => return Err(BAD),
    };
    if block && !nft_installed() {
        install_nftables()?;
    }
    let mut state = load_state();
    state.block_ping = block;
    apply_state(&state)?;
    read_status()
}

fn save_rule(raw: &str) -> Result<Value> {
    #[derive(Deserialize)]
    struct Payload {
        #[serde(default)]
        id: String,
        protocol: String,
        ports: String,
        #[serde(default)]
        source: String,
        strategy: String,
        direction: String,
        #[serde(default)]
        remark: String,
    }
    let p: Payload = serde_json::from_str(raw).map_err(|_| BAD)?;
    let protocol = p.protocol.to_ascii_lowercase();
    if !matches!(protocol.as_str(), "tcp" | "udp" | "tcp/udp") {
        return Err((400, "协议仅支持 TCP、UDP 或 TCP/UDP"));
    }
    let strategy = p.strategy.to_ascii_lowercase();
    if !matches!(strategy.as_str(), "allow" | "deny") {
        return Err((400, "策略仅支持放行或拒绝"));
    }
    let direction = p.direction.to_ascii_lowercase();
    if !matches!(direction.as_str(), "in" | "out") {
        return Err((400, "方向仅支持入站或出站"));
    }
    let ports = parse_ports_spec(&p.ports)?;
    let source = parse_source_spec(&p.source)?;
    if ports == "all" && source == "all" {
        return Err((400, "不能同时将端口和来源均设为全部"));
    }
    let remark = p.remark.trim().chars().take(80).collect::<String>();

    let mut state = load_state();
    if p.id.is_empty() {
        if state.rules.len() >= MAX_RULES {
            return Err((409, "端口规则数量已达上限（256 条）"));
        }
        state.rules.insert(
            0,
            PortRule {
                id: new_id(),
                protocol,
                ports,
                source,
                strategy,
                direction,
                remark,
                created_at: now_unix(),
            },
        );
    } else if let Some(rule) = state.rules.iter_mut().find(|r| r.id == p.id) {
        rule.protocol = protocol;
        rule.ports = ports;
        rule.source = source;
        rule.strategy = strategy;
        rule.direction = direction;
        rule.remark = remark;
    } else {
        return Err((404, "未找到对应的端口规则"));
    }

    if state.enabled && nft_installed() {
        apply_state(&state)?;
    } else {
        save_state(&state)?;
    }
    read_status()
}

fn delete_rules(raw: &str) -> Result<Value> {
    #[derive(Deserialize)]
    struct Payload {
        ids: Vec<String>,
    }
    let p: Payload = serde_json::from_str(raw).map_err(|_| BAD)?;
    if p.ids.is_empty() {
        return Err(BAD);
    }
    let mut state = load_state();
    let before = state.rules.len();
    state.rules.retain(|r| !p.ids.contains(&r.id));
    if state.rules.len() == before {
        return Err((404, "未找到要删除的规则"));
    }
    if state.enabled && nft_installed() {
        apply_state(&state)?;
    } else {
        save_state(&state)?;
    }
    read_status()
}

fn sync_firewall() -> Result<Value> {
    let state = load_state();
    if nft_installed() {
        apply_state(&state)?;
    }
    read_status()
}

fn save_forward(raw: &str) -> Result<Value> {
    #[derive(Deserialize)]
    struct Payload {
        #[serde(default)]
        id: String,
        protocol: String,
        src_port: u16,
        #[serde(default)]
        dst_ip: String,
        dst_port: u16,
        #[serde(default)]
        remark: String,
    }
    let p: Payload = serde_json::from_str(raw).map_err(|_| BAD)?;
    let protocol = p.protocol.to_ascii_lowercase();
    if !matches!(protocol.as_str(), "tcp" | "udp" | "tcp/udp") {
        return Err((400, "协议仅支持 TCP、UDP 或 TCP/UDP"));
    }
    if p.src_port == 0 || p.dst_port == 0 || (18089..=18091).contains(&p.src_port) {
        return Err((400, "源端口与目标端口需为 1-65535，且不能占用面板端口"));
    }
    let dst_ip = if p.dst_ip.trim().is_empty() {
        "127.0.0.1".to_owned()
    } else {
        let ip: std::net::Ipv4Addr = p
            .dst_ip
            .trim()
            .parse()
            .map_err(|_| (400, "目标 IP 请填写有效的 IPv4 地址，或留空表示本机转发"))?;
        if ip.is_unspecified() || ip.is_multicast() {
            return Err((400, "目标 IP 不能为未指定地址或组播地址"));
        }
        ip.to_string()
    };
    if dst_ip == "127.0.0.1" && p.src_port == p.dst_port {
        return Err((400, "本机转发时源端口与目标端口不能相同"));
    }
    let remark = p.remark.trim().chars().take(80).collect::<String>();

    if !nft_installed() {
        install_nftables()?;
    }

    let mut state = load_state();
    let conflict = state.forwards.iter().any(|f| {
        f.id != p.id
            && f.src_port == p.src_port
            && (f.protocol == "tcp/udp" || protocol == "tcp/udp" || f.protocol == protocol)
    });
    if conflict {
        return Err((409, "该源端口与协议已存在转发规则"));
    }

    if p.id.is_empty() {
        if state.forwards.len() >= MAX_FORWARDS {
            return Err((409, "端口转发规则数量已达上限（64 条）"));
        }
        state.forwards.insert(
            0,
            ForwardRule {
                id: new_id(),
                protocol,
                src_port: p.src_port,
                dst_ip,
                dst_port: p.dst_port,
                remark,
                created_at: now_unix(),
            },
        );
    } else if let Some(f) = state.forwards.iter_mut().find(|x| x.id == p.id) {
        f.protocol = protocol;
        f.src_port = p.src_port;
        f.dst_ip = dst_ip;
        f.dst_port = p.dst_port;
        f.remark = remark;
    } else {
        return Err((404, "未找到对应的转发规则"));
    }

    apply_state(&state)?;
    read_status()
}

fn delete_forward(id: &str) -> Result<Value> {
    let mut state = load_state();
    let before = state.forwards.len();
    state.forwards.retain(|f| f.id != id);
    if state.forwards.len() == before {
        return Err((404, "未找到对应的转发规则"));
    }
    if nft_installed() {
        apply_state(&state)?;
    } else {
        save_state(&state)?;
    }
    read_status()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ports_and_sources() {
        assert_eq!(parse_ports_spec("80, 88, 90-99, 110-120").unwrap(), "80,88,90-99,110-120");
        assert!(parse_ports_spec("99-90").is_err());
        assert!(parse_ports_spec("0").is_err());
        assert_eq!(parse_source_spec("192.168.1.1, 10.0.0.0/24").unwrap(), "192.168.1.1,10.0.0.0/24");
        assert!(parse_source_spec("10.0.0.0/33").is_err());
    }

    #[test]
    fn renders_nft_rules_and_forwards() {
        let state = FirewallState {
            enabled: true,
            block_ping: true,
            rules: vec![
                PortRule {
                    id: "1".into(),
                    protocol: "tcp".into(),
                    ports: "22,80-81".into(),
                    source: "all".into(),
                    strategy: "allow".into(),
                    direction: "in".into(),
                    remark: "ssh".into(),
                    created_at: 0,
                },
                PortRule {
                    id: "2".into(),
                    protocol: "tcp/udp".into(),
                    ports: "all".into(),
                    source: "203.0.113.5".into(),
                    strategy: "deny".into(),
                    direction: "in".into(),
                    remark: "ban".into(),
                    created_at: 0,
                },
            ],
            forwards: vec![
                ForwardRule {
                    id: "f1".into(),
                    protocol: "tcp".into(),
                    src_port: 8080,
                    dst_ip: "127.0.0.1".into(),
                    dst_port: 80,
                    remark: "local".into(),
                    created_at: 0,
                },
                ForwardRule {
                    id: "f2".into(),
                    protocol: "udp".into(),
                    src_port: 9000,
                    dst_ip: "10.0.0.5".into(),
                    dst_port: 9001,
                    remark: "remote".into(),
                    created_at: 0,
                },
            ],
        };
        let nft = render_nft_script(&state);
        assert!(nft.contains("icmp type echo-request drop"));
        assert!(nft.contains("nd-neighbor-solicit"));
        assert!(nft.contains("tcp dport { 22, 80-81 } accept"));
        assert!(nft.contains("ip saddr 203.0.113.5 drop"));
        assert!(nft.contains("tcp dport 8080 redirect to :80"));
        assert!(nft.contains("udp dport 9000 dnat to 10.0.0.5:9001"));
        assert!(nft.contains("ip daddr 10.0.0.5 udp dport 9001 masquerade"));
    }

    #[test]
    fn parses_nginx_listen_ports_and_skips_loopback() {
        let conf = r#"
server {
    listen 80;
    listen [::]:443 ssl;
    listen 0.0.0.0:8443 ssl http2;
    listen 127.0.0.1:18090;
    listen [::1]:18091;
    # listen 9999;
}
"#;
        assert_eq!(parse_nginx_listen_ports(conf), vec![80, 443, 8443]);
    }
}

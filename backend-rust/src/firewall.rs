//! System firewall (port rules, ICMP ping block, and NAT port forwarding) backed by nftables.
//! Uses dedicated tables (`inet armguard_fw` and `ip armguard_nat`) so Docker rules are never disturbed.
use super::{failure, run, text, Result, BAD};
use crate::protocol::{website_firewall as fw, Admin};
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
    if r.name == "allow_panel" {
        ensure_port_allowed(
            r.target.parse().map_err(|_| BAD)?,
            "MintPanel HTTPS 面板端口（自动放行）",
        )?;
        return Ok(Value::Null);
    }
    let _lock = (r.name != "read").then(lock_rules).transpose()?;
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
            .create_new(true)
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

fn load_state() -> Result<FirewallState> {
    match fs::read(STATE_FILE) {
        Ok(data) => {
            serde_json::from_slice(&data).map_err(|_| (500, "防火墙配置损坏，已保留现有规则"))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(FirewallState::default()),
        Err(e) => Err(failure(e)),
    }
}

fn lock_rules() -> Result<fs::File> {
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open("/run/armguard-firewall.lock")
        .map_err(failure)?;
    rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| (409, "防火墙正在更新，请稍后再试"))?;
    Ok(file)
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

#[path = "firewall/nft.rs"]
mod nft;
use nft::*;

fn ensure_boot_unit(active: bool) -> Result<()> {
    let unit_content = format!(
        "[Unit]\nDescription=MintPanel System Firewall\nAfter=network-pre.target\nBefore=network.target\n\n[Service]\nType=oneshot\nRemainAfterExit=yes\nExecStart={} -f {NFT_FILE}\n\n[Install]\nWantedBy=multi-user.target\n",
        nft_bin()
    );
    write_atomic(Path::new(UNIT_FILE), unit_content.as_bytes(), 0o644)?;
    if !run("/usr/bin/systemctl", &["daemon-reload"]) {
        return Err((500, "无法重载防火墙启动单元"));
    }
    let op = if active { "enable" } else { "disable" };
    if !run("/usr/bin/systemctl", &[op, "armguard-firewall.service"]) {
        return Err((500, "无法更新防火墙开机状态"));
    }
    Ok(())
}

fn apply_state(state: &FirewallState) -> Result<()> {
    apply_config(state, false)
}

// The website worker can change rules in /etc/armguard-v1, but must not
// rewrite systemd units or forwarding sysctls for an inbound port change.
fn apply_config(state: &FirewallState, website_only: bool) -> Result<()> {
    if !nft_installed() {
        return Err((409, "系统尚未安装 nftables，请先点击「安装防火墙组件」"));
    }

    let before = load_state()?;
    let file = Path::new(NFT_FILE);
    let next = render_nft_script(state);
    let candidate = file.with_extension("pending");
    write_atomic(&candidate, next.as_bytes(), 0o600)?;
    let nft = |unit: &str, args: &[&str]| {
        if website_only {
            run(nft_bin(), &args[1..])
        } else {
            run_privileged(unit, args)
        }
    };
    let checked = nft(
        "armguard-fw-check",
        &[nft_bin(), "-c", "-f", candidate.to_str().ok_or(BAD)?],
    );
    if !checked {
        let _ = fs::remove_file(candidate);
        return Err((409, "规则校验失败，已有防火墙配置未改变"));
    }
    if !website_only && state
        .forwards
        .iter()
        .any(|f| !f.dst_ip.is_empty() && f.dst_ip != "127.0.0.1")
    {
        write_atomic(
            Path::new(SYSCTL_FWD),
            b"# Managed by ArmGuard port forwarding\nnet.ipv4.ip_forward = 1\n",
            0o644,
        )?;
        if !run_privileged(
            "armguard-fw-sysctl",
            &["/usr/sbin/sysctl", "-p", SYSCTL_FWD],
        ) {
            return Err((500, "启用 IPv4 转发失败"));
        }
    }
    let active = |s: &FirewallState| s.enabled || s.block_ping || !s.forwards.is_empty();
    let load = || nft("armguard-fw-apply", &[nft_bin(), "-f", NFT_FILE]);
    fs::rename(candidate, file).map_err(failure)?;
    let result = (|| {
        if !load() {
            return Err((500, "应用防火墙规则失败"));
        }
        if !website_only {
            ensure_boot_unit(active(state))?;
        }
        save_state(state)
    })();
    if result.is_err() {
        write_atomic(file, render_nft_script(&before).as_bytes(), 0o600)?;
        if !load() {
            return Err((500, "恢复防火墙失败，请从服务器控制台检查规则"));
        }
        if !website_only {
            ensure_boot_unit(active(&before))?;
        }
    }
    result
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

pub(crate) fn detect_panel_entry_port() -> Option<u16> {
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
        push_unique(p, "MintPanel 当前面板端口（自动保护）");
    }
    if let Some(p) = detect_armguard_https_port() {
        push_unique(p, "MintPanel HTTPS 面板端口（自动保护）");
    }
    if let Some(p) = detect_panel_entry_port() {
        push_unique(p, "MintPanel 自定义面板入口（自动保护）");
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
        push_unique(panel_port, "MintPanel 面板服务端口（自动保护）");
    }
    found
}

fn covers(spec: &str, port: u16) -> bool {
    spec == "all"
        || spec.split(',').any(|s| {
            let (lo, hi) = s.split_once('-').unwrap_or((s, s));
            matches!((lo.parse::<u16>(),hi.parse::<u16>()),(Ok(a),Ok(b)) if a<=port && port<=b)
        })
}

fn missing_website_ports(state: &FirewallState, tls: bool) -> Result<Vec<u16>> {
    let mut missing = Vec::new();
    for (port, conflict) in [(80, fw::HTTP), (443, fw::HTTPS)] {
        if port == 443 && !tls {
            continue;
        }
        check_conflicts(state, port).map_err(|_| (409, conflict))?;
        if !state.enabled {
            continue;
        }
        let mut allowed = state.rules.iter().filter(|r| {
            r.direction == "in" && r.strategy == "allow"
                && (r.protocol != "udp" || r.ports == "all") && covers(&r.ports, port)
        });
        if allowed.clone().any(|r| r.source.split(',').any(|ip| matches!(ip, "all" | "0.0.0.0/0" | "::/0"))) {
            continue;
        }
        if allowed.next().is_some() {
            return Err((409, conflict));
        }
        missing.push(port);
    }
    if state.rules.len() + missing.len() > MAX_RULES {
        return Err((409, fw::FULL));
    }
    Ok(missing)
}

pub(crate) struct WebsitePorts {
    _lock: fs::File,
    state: FirewallState,
}

const WEBSITE_ERROR: (u16, &str) = (500, fw::FAILED);

// Preflight both ports together. Only hold the lock through publication when
// rules are missing, and never across a network request to the CA.
pub(crate) fn website_ports(tls: bool) -> Result<Option<WebsitePorts>> {
    let lock = lock_rules().map_err(|(code, _)| (code, WEBSITE_ERROR.1))?;
    let mut state = load_state().map_err(|_| WEBSITE_ERROR)?;
    let ports = missing_website_ports(&state, tls)?;
    if ports.is_empty() {
        return Ok(None);
    }
    validate_management(&state).map_err(|_| WEBSITE_ERROR)?;
    for port in ports {
        state.rules.push(PortRule {
            id: format!("{}-web-{port}", new_id()),
            protocol: "tcp".into(),
            ports: port.to_string(),
            source: "all".into(),
            strategy: "allow".into(),
            direction: "in".into(),
            remark: if port == 80 { "网站 HTTP 与证书验证（自动放行）" } else { "网站 HTTPS（自动放行）" }.into(),
            created_at: now_unix(),
        });
    }
    Ok(Some(WebsitePorts { _lock: lock, state }))
}

impl WebsitePorts {
    pub(crate) fn apply(self) -> Result<()> {
        apply_config(&self.state, true).map_err(|_| WEBSITE_ERROR)
    }
}

fn check_conflicts(state: &FirewallState, port: u16) -> Result<()> {
    if state
        .forwards
        .iter()
        .any(|f| f.protocol != "udp" && f.src_port == port)
        || (state.enabled
            && state.rules.iter().any(|r| {
                r.direction == "in"
                    && r.strategy == "deny"
                    && (r.protocol != "udp" || r.ports == "all")
                    && r.source
                        .split(',')
                        .any(|ip| matches!(ip, "all" | "0.0.0.0/0" | "::/0"))
                    && covers(&r.ports, port)
            }))
    {
        return Err((409, "拒绝或转发规则与 SSH 或面板端口冲突，请先调整规则"));
    }
    Ok(())
}

fn protected_ports() -> Vec<u16> {
    let mut ports = vec![detect_ssh_port()];
    ports.extend(detect_armguard_https_port());
    ports.extend(detect_panel_entry_port());
    ports
}

fn validate_management(state: &FirewallState) -> Result<()> {
    for p in protected_ports() {
        check_conflicts(state, p)?;
        if state.enabled
            && !state.rules.iter().any(|r| {
                r.direction == "in"
                    && r.strategy == "allow"
                    && r.protocol != "udp"
                    && covers(&r.ports, p)
            })
        {
            return Err((409, "请保留至少一条放行 SSH 和面板管理端口的规则"));
        }
    }
    Ok(())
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

pub(crate) fn ensure_port_allowed(port: u16, remark: &str) -> Result<()> {
    let _lock = lock_rules()?;
    let mut state = load_state()?;
    if port == 0 {
        return Err(BAD);
    }
    check_conflicts(&state, port)?;
    if !state.enabled {
        return Ok(());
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
    }
    apply_state(&state)
}

pub(super) fn ensure_ssh_port_allowed(port: u16) -> Result<()> {
    ensure_port_allowed(port, "SSH 端口（自动放行）")
}

fn read_status() -> Result<Value> {
    let state = load_state()?;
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
    let mut state = load_state()?;
    state.enabled = enable;
    if enable {
        seed_essential_rules(&mut state, client_port);
        validate_management(&state)?;
        if let Some(port) = client_port {
            check_conflicts(&state, port)?;
        }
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
    let mut state = load_state()?;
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

    let mut state = load_state()?;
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

    if state.enabled {
        validate_management(&state)?;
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
    let mut state = load_state()?;
    let before = state.rules.len();
    state.rules.retain(|r| !p.ids.contains(&r.id));
    if state.rules.len() == before {
        return Err((404, "未找到要删除的规则"));
    }
    if state.enabled {
        validate_management(&state)?;
        apply_state(&state)?;
    } else {
        save_state(&state)?;
    }
    read_status()
}

fn sync_firewall() -> Result<Value> {
    let state = load_state()?;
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
    if protocol != "udp" && protected_ports().contains(&p.src_port) {
        return Err((409, "转发不能占用 SSH 或面板端口"));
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

    let mut state = load_state()?;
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
    let mut state = load_state()?;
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
    fn website_ports_reuse_ranges_without_overriding_restrictions() {
        let mut state = FirewallState::default();
        assert!(missing_website_ports(&state, true).unwrap().is_empty());
        state.enabled = true;
        assert_eq!(missing_website_ports(&state, false).unwrap(), [80]);
        assert_eq!(missing_website_ports(&state, true).unwrap(), [80, 443]);
        let mut rule = PortRule {
            id: "user".into(), protocol: "tcp/udp".into(), ports: "22,79-81".into(),
            source: "all".into(), strategy: "allow".into(), direction: "in".into(),
            remark: String::new(), created_at: 0,
        };
        state.rules.push(rule.clone());
        assert_eq!(missing_website_ports(&state, true).unwrap(), [443]);
        rule.ports = "443".into();
        rule.source = "192.0.2.0/24".into();
        state.rules.push(rule);
        assert_eq!(missing_website_ports(&state, true), Err((409, fw::HTTPS)));
        assert!(missing_website_ports(&state, false).unwrap().is_empty());
        state.rules[1].strategy = "deny".into();
        assert_eq!(missing_website_ports(&state, true).unwrap(), [443]);
        state.rules[1].source = "all".into();
        assert_eq!(missing_website_ports(&state, true), Err((409, fw::HTTPS)));
        state.rules[1].protocol = "udp".into();
        assert_eq!(missing_website_ports(&state, true).unwrap(), [443]);
        state.forwards.push(ForwardRule {
            id: "forward".into(), protocol: "tcp".into(), src_port: 80,
            dst_ip: "127.0.0.1".into(), dst_port: 8080, remark: String::new(), created_at: 0,
        });
        assert_eq!(missing_website_ports(&state, true), Err((409, fw::HTTP)));
    }

    #[test]
    fn prevents_management_lockout_without_blocking_source_bans() {
        let mut state = FirewallState {
            enabled: true,
            ..Default::default()
        };
        state.rules.push(PortRule {
            id: "rule".into(),
            protocol: "tcp".into(),
            ports: "22,8080-9000".into(),
            source: "all".into(),
            strategy: "deny".into(),
            direction: "in".into(),
            remark: String::new(),
            created_at: 0,
        });
        assert!(check_conflicts(&state, 8443).is_err());
        assert!(check_conflicts(&state, 22).is_err());
        assert!(check_conflicts(&state, 443).is_ok());
        state.rules[0].source = "192.0.2.10".into();
        assert!(check_conflicts(&state, 22).is_ok());
    }
    #[test]
    fn parses_ports_and_sources() {
        assert_eq!(
            parse_ports_spec("80, 88, 90-99, 110-120").unwrap(),
            "80,88,90-99,110-120"
        );
        assert!(parse_ports_spec("99-90").is_err());
        assert!(parse_ports_spec("0").is_err());
        assert_eq!(
            parse_source_spec("192.168.1.1, 10.0.0.0/24").unwrap(),
            "192.168.1.1,10.0.0.0/24"
        );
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
        assert!(nft.contains("ct original proto-dst 8080 tcp dport 80 accept"));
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

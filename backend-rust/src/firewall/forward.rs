use super::*;
use nix::sys::socket::{self, sockopt, AddressFamily, SockFlag, SockType, SockaddrStorage};
use std::os::fd::{AsRawFd, OwnedFd};

pub(super) const SERVICE: &str = "armguard-forward.service";
pub(super) const UNIT: &str = "/etc/systemd/system/armguard-forward.service";
const UNIT_CONTENT: &str = include_str!("armguard-forward.service");

pub(crate) fn bind(addr: SocketAddr, protocol: &str) -> std::io::Result<OwnedFd> {
    let family = if addr.is_ipv6() {
        AddressFamily::Inet6
    } else {
        AddressFamily::Inet
    };
    let kind = if protocol == "tcp" {
        SockType::Stream
    } else {
        SockType::Datagram
    };
    let sock = socket::socket(
        family,
        kind,
        SockFlag::SOCK_CLOEXEC | SockFlag::SOCK_NONBLOCK,
        None,
    )?;
    if addr.is_ipv6() {
        socket::setsockopt(&sock, sockopt::Ipv6V6Only, &true)?;
    }
    if kind == SockType::Stream {
        socket::setsockopt(&sock, sockopt::ReuseAddr, &true)?;
    } else if addr.is_ipv6() {
        socket::setsockopt(&sock, sockopt::Ipv6RecvPacketInfo, &true)?;
    } else {
        socket::setsockopt(&sock, sockopt::Ipv4PacketInfo, &true)?;
    }
    socket::bind(sock.as_raw_fd(), &SockaddrStorage::from(addr))?;
    Ok(sock)
}

// Detect occupied ports before allowing traffic or restarting working routes.
pub(super) fn preflight(old: &FirewallState, next: &FirewallState) -> Result<()> {
    for f in next.forwards.iter().filter(|f| f.relay()) {
        for proto in f.protocols() {
            if old.forwards.iter().any(|r| {
                r.relay()
                    && r.family == f.family
                    && r.src_port == f.src_port
                    && r.protocols().contains(proto)
            }) {
                continue;
            }
            let (addr, _) = f.endpoints()?;
            bind(addr, proto).map_err(|e| match e.kind() {
                std::io::ErrorKind::AddrInUse => (409, "入口端口已被其他程序占用，请更换端口"),
                _ => (
                    409,
                    "无法绑定转发入口，请检查服务器是否启用了对应的 IP 类型",
                ),
            })?;
        }
    }
    Ok(())
}

impl Family {
    fn loopback(self) -> &'static str {
        match self {
            Self::Ipv4 => "127.0.0.1",
            Self::Ipv6 => "::1",
        }
    }
}

impl ForwardRule {
    pub(crate) fn protocols(&self) -> &'static [&'static str] {
        match self.protocol.as_str() {
            "tcp" => &["tcp"],
            "udp" => &["udp"],
            "tcp/udp" => &["tcp", "udp"],
            _ => &[],
        }
    }

    pub(crate) fn relay(&self) -> bool {
        self.family == Family::Ipv6 || self.dst_ip.contains(':')
    }

    pub(super) fn local(&self) -> bool {
        self.dst_ip.is_empty() || self.dst_ip == self.family.loopback()
    }

    pub(crate) fn endpoints(&self) -> Result<(SocketAddr, SocketAddr)> {
        let listen = match self.family {
            Family::Ipv4 => IpAddr::from([0; 4]),
            Family::Ipv6 => IpAddr::from([0; 16]),
        };
        let ip = target(self.family, &self.dst_ip)?;
        Ok((
            SocketAddr::new(listen, self.src_port),
            SocketAddr::new(ip, self.dst_port),
        ))
    }
}

fn target(family: Family, value: &str) -> Result<IpAddr> {
    let raw = value.trim();
    let raw = if raw.is_empty() {
        family.loopback()
    } else {
        raw
    };
    let raw = raw
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .filter(|s| s.contains(':'))
        .unwrap_or(raw);
    let ip: IpAddr = raw
        .parse()
        .map_err(|_| (400, "请填写 IPv4 或 IPv6 地址，端口单独填写"))?;
    if ip.is_unspecified() || ip.is_multicast() || matches!(ip, IpAddr::V4(v) if v.is_broadcast()) {
        return Err((400, "目标不能是未指定地址、组播或广播地址"));
    }
    if let IpAddr::V6(v) = ip {
        if v.to_ipv4_mapped().is_some() {
            return Err((400, "IPv4 映射地址请直接填写对应的 IPv4 地址"));
        }
        if v.is_unicast_link_local() {
            return Err((400, "IPv6 链路本地地址需要指定网卡，请改用可路由的地址"));
        }
    }
    Ok(ip)
}

// A relay opens a new local socket. Reject loops through another listener,
// including opposite-family routes on the same host and port.
pub(crate) fn check_routes(rules: &[ForwardRule]) -> Result<()> {
    use std::collections::{HashMap, HashSet};
    if !rules.iter().any(ForwardRule::relay) {
        return Ok(());
    }
    let local: HashSet<IpAddr> = nix::ifaddrs::getifaddrs()
        .map_err(|_| (500, "无法读取网卡地址，请稍后重试"))?
        .filter_map(|interface| interface.address)
        .filter_map(|addr| {
            addr.as_sockaddr_in()
                .map(|v| IpAddr::V4(v.ip()))
                .or_else(|| addr.as_sockaddr_in6().map(|v| IpAddr::V6(v.ip())))
        })
        .collect();
    let mut edges = HashMap::new();
    for rule in rules.iter().filter(|r| r.relay()) {
        let (listen, dest) = rule.endpoints()?;
        if rule.protocols().is_empty() || listen.port() == 0 || dest.port() == 0 {
            return Err(BAD);
        }
        if dest.ip().is_loopback() || local.contains(&dest.ip()) {
            for proto in rule.protocols() {
                edges.insert(
                    (listen.is_ipv6(), listen.port(), proto),
                    (dest.is_ipv6(), dest.port(), proto),
                );
            }
        }
    }
    for start in edges.keys() {
        let mut seen = HashSet::new();
        let mut key = start;
        while let Some(next) = edges.get(key) {
            if !seen.insert(key) {
                return Err((409, "转发目标会绕回本机入口，请调整目标地址或端口"));
            }
            key = next;
        }
    }
    Ok(())
}

pub(super) fn upsert(state: &mut FirewallState, raw: &str, protected: &[u16]) -> Result<()> {
    #[derive(Deserialize)]
    struct Payload {
        #[serde(default)]
        id: String,
        protocol: String,
        family: Option<Family>,
        src_port: u16,
        #[serde(default)]
        dst_ip: String,
        dst_port: u16,
        #[serde(default)]
        remark: String,
    }
    let p: Payload = serde_json::from_str(raw)
        .map_err(|_| (400, "请检查入口 IP 类型和端口，端口范围为 1 至 65535"))?;
    let existing = state.forwards.iter().position(|f| f.id == p.id);
    let family = p
        .family
        .or_else(|| existing.map(|i| state.forwards[i].family))
        .unwrap_or_default();
    let protocol = p.protocol.to_ascii_lowercase();
    if !matches!(protocol.as_str(), "tcp" | "udp" | "tcp/udp") {
        return Err((400, "协议仅支持 TCP、UDP 或 TCP/UDP"));
    }
    if p.src_port == 0 || p.dst_port == 0 || (18089..=18091).contains(&p.src_port) {
        return Err((400, "入口与目标端口需为 1 至 65535，且入口不能占用面板端口"));
    }
    if protocol != "udp" && protected.contains(&p.src_port) {
        return Err((409, "转发不能占用 SSH 或面板端口"));
    }
    let dst_ip = target(family, &p.dst_ip)?.to_string();
    if dst_ip == family.loopback() && p.src_port == p.dst_port {
        return Err((400, "同一 IP 类型的本机转发需使用不同端口"));
    }
    if state.forwards.iter().any(|f| {
        f.id != p.id
            && f.family == family
            && f.src_port == p.src_port
            && (f.protocol == "tcp/udp" || protocol == "tcp/udp" || f.protocol == protocol)
    }) {
        return Err((409, "该 IP 类型的入口端口与协议已存在转发规则"));
    }
    let mut rule = ForwardRule {
        id: p.id,
        family,
        protocol,
        src_port: p.src_port,
        dst_ip,
        dst_port: p.dst_port,
        remark: p.remark.trim().chars().take(80).collect(),
        created_at: now_unix(),
    };
    if rule.id.is_empty() {
        if state.forwards.len() >= MAX_FORWARDS {
            return Err((409, "端口转发规则数量已达上限（64 条）"));
        }
        rule.id = new_id();
        state.forwards.insert(0, rule);
    } else if let Some(i) = existing {
        rule.created_at = state.forwards[i].created_at;
        state.forwards[i] = rule;
    } else {
        return Err((404, "未找到对应的转发规则"));
    }
    check_routes(&state.forwards)
}

fn routes(state: &FirewallState) -> impl Iterator<Item = (Family, u16, &str, &str, u16)> {
    state.forwards.iter().filter(|f| f.relay()).map(|f| {
        (
            f.family,
            f.src_port,
            f.protocol.as_str(),
            f.dst_ip.as_str(),
            f.dst_port,
        )
    })
}

pub(super) fn sync_service(old: &FirewallState, next: &FirewallState) -> Result<()> {
    let ctl = |args: &[&str]| run("/usr/bin/systemctl", args);
    let path = Path::new(UNIT);
    if routes(next).next().is_none() {
        if path.exists() {
            if !ctl(&["disable", "--now", SERVICE]) {
                return Err((500, "无法停止端口转发服务"));
            }
            fs::remove_file(path).map_err(failure)?;
        }
        return Ok(());
    }
    let changed = fs::read_to_string(path).as_deref().ok() != Some(UNIT_CONTENT);
    if changed {
        write_atomic(path, UNIT_CONTENT.as_bytes(), 0o644)?;
        if !ctl(&["daemon-reload"]) {
            return Err((500, "无法加载端口转发服务"));
        }
    }
    if !ctl(&["is-enabled", "--quiet", SERVICE]) && !ctl(&["enable", SERVICE]) {
        return Err((500, "无法设置端口转发开机启动"));
    }
    if changed || !routes(old).eq(routes(next)) || !super::super::active(SERVICE) {
        // Type=notify acknowledges startup only after every listener has bound.
        if !ctl(&["restart", SERVICE]) {
            return Err((
                409,
                "转发未启动，请检查入口端口是否被占用，以及服务器是否启用了 IPv6",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(family: &str, ip: &str, protocol: &str) -> Value {
        json!({"family":family, "src_port":5000, "dst_ip":ip, "dst_port":6000, "protocol":protocol})
    }

    #[test]
    fn legacy_and_ipv6_can_share_a_port_without_crossing_firewall_rules() {
        let mut state: FirewallState = serde_json::from_value(json!({
            "enabled": true, "block_ping":false,
            "forwards":[{"id":"old","protocol":"tcp","src_port":5000,"dst_ip":"192.0.2.7","dst_port":6001}]
        })).unwrap();
        assert_eq!(state.forwards[0].family, Family::Ipv4);
        let add = |s: &mut FirewallState, f, ip, proto| {
            upsert(s, &payload(f, ip, proto).to_string(), &[])
        };
        add(&mut state, "ipv6", "192.0.2.8", "tcp").unwrap();
        add(&mut state, "ipv4", "[2001:db8::2]", "udp").unwrap();
        assert_eq!(state.forwards[0].dst_ip, "2001:db8::2");
        assert_eq!(add(&mut state, "ipv6", "", "tcp/udp").unwrap_err().0, 409);
        let rendered = render_nft_script(&state);
        assert!(rendered.contains("tcp dport 5000 dnat to 192.0.2.7:6001"));
        assert!(rendered.contains("meta nfproto ipv6 tcp dport 5000 accept"));
        assert!(rendered.contains("meta nfproto ipv4 udp dport 5000 accept"));
        assert!(!rendered.contains("192.0.2.8") && !rendered.contains("2001:db8::2"));
        assert!(!rendered.contains("meta nfproto ipv6 udp dport 5000 accept"));
    }

    #[test]
    fn empty_target_tracks_ingress_and_cross_family_cycles_are_rejected() {
        let mut state = FirewallState::default();
        let mut v6 = payload("ipv6", "", "tcp");
        upsert(&mut state, &v6.to_string(), &[]).unwrap();
        assert_eq!(state.forwards[0].dst_ip, "::1");
        v6["id"] = json!(state.forwards[0].id);
        v6["dst_ip"] = json!("127.0.0.1");
        v6["dst_port"] = json!(5000);
        upsert(&mut state, &v6.to_string(), &[]).unwrap();
        assert_eq!(state.forwards.len(), 1);
        let mut back = payload("ipv4", "::1", "tcp/udp");
        back["dst_port"] = json!(5000);
        assert_eq!(
            upsert(&mut state, &back.to_string(), &[]).unwrap_err().0,
            409
        );
    }

    #[test]
    fn invalid_targets_and_management_ports_are_not_accepted() {
        for ip in [
            "::",
            "ff02::1",
            "fe80::1",
            "::ffff:192.0.2.1",
            "[::1]:80",
            "0.0.0.0",
            "host",
        ] {
            assert!(target(Family::Ipv6, ip).is_err(), "{ip}");
        }
        let mut state = FirewallState::default();
        let raw = payload("ipv6", "192.0.2.10", "tcp").to_string();
        assert_eq!(upsert(&mut state, &raw, &[5000]).unwrap_err().0, 409);
        assert!(state.forwards.is_empty());
    }
}

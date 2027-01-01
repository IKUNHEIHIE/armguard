//! One single-threaded worker for all mappings involving IPv6.
use crate::admin::firewall::{
    forward::{bind, check_routes},
    FirewallState,
};
use nix::libc;
use nix::sys::socket::{self, ControlMessage, ControlMessageOwned, MsgFlags, SockaddrStorage};
use std::io::{IoSlice, IoSliceMut};
use std::net::IpAddr;
use std::os::fd::AsRawFd;
use std::{
    collections::HashMap,
    io::{self, Read},
    net::SocketAddr,
    os::{
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr as UnixAddr, UnixDatagram},
    },
    sync::Arc,
    time::Duration,
};
use tokio::io::Interest;
use tokio::{
    net::{TcpListener, TcpStream, UdpSocket},
    sync::Semaphore,
    task::JoinSet,
    time::{timeout, Instant},
};

const UDP_IDLE: Duration = Duration::from_secs(60);
const TCP_IDLE: Duration = Duration::from_secs(15 * 60);
const CONNECT: Duration = Duration::from_secs(10);

fn ready() -> io::Result<()> {
    let path = std::env::var("NOTIFY_SOCKET").map_err(io::Error::other)?;
    let addr = match path.strip_prefix('@') {
        Some(name) => UnixAddr::from_abstract_name(name.as_bytes())?,
        None => UnixAddr::from_pathname(path)?,
    };
    UnixDatagram::unbound()?.send_to_addr(b"READY=1", &addr)?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
pub(super) async fn run() -> io::Result<()> {
    let state: FirewallState = serde_json::from_reader(io::stdin().lock().take(1024 * 1024))?;
    check_routes(&state.forwards).map_err(|(_, msg)| io::Error::other(msg))?;
    let tcp_slots = Arc::new(Semaphore::new(256));
    let udp_slots = Arc::new(Semaphore::new(128));
    let mut tasks = JoinSet::new();
    for rule in state.forwards.iter().filter(|f| f.relay()) {
        let (addr, target) = rule.endpoints().map_err(|(_, msg)| io::Error::other(msg))?;
        for &protocol in rule.protocols() {
            if protocol == "tcp" {
                let sock = bind(addr, protocol)?;
                socket::listen(&sock, socket::Backlog::new(128)?)?;
                tasks.spawn(tcp(
                    TcpListener::from_std(sock.into())?,
                    target,
                    tcp_slots.clone(),
                ));
            } else {
                let sock = bind(addr, protocol)?;
                tasks.spawn(udp(
                    UdpSocket::from_std(sock.into())?,
                    target,
                    udp_slots.clone(),
                ));
            }
        }
    }
    if tasks.is_empty() {
        return Err(io::Error::other("no forwarding rules"));
    }
    ready()?;
    // Only an unexpected listener failure ends the worker. Let systemd restart it.
    eprintln!(
        "MintPanel forwarding listener stopped: {:?}",
        tasks.join_next().await
    );
    std::process::exit(1);
}

async fn tcp(listener: TcpListener, dest: SocketAddr, slots: Arc<Semaphore>) -> io::Result<()> {
    loop {
        let (stream, _) = match listener.accept().await {
            Ok(pair) => pair,
            Err(e) if e.kind() == io::ErrorKind::ConnectionAborted => continue,
            Err(e) => return Err(e),
        };
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            continue;
        };
        tokio::spawn(async move {
            let _slot = slot;
            if let Ok(Ok(upstream)) = timeout(CONNECT, TcpStream::connect(dest)).await {
                let _ = pump(stream, upstream).await;
            }
        });
    }
}

// Traffic in either direction keeps the connection alive. Preserve TCP half-close.
async fn pump(mut client: TcpStream, mut upstream: TcpStream) -> io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let last = std::sync::Mutex::new(Instant::now());
    async fn pipe(
        mut reader: tokio::net::tcp::ReadHalf<'_>,
        mut writer: tokio::net::tcp::WriteHalf<'_>,
        last: &std::sync::Mutex<Instant>,
    ) -> io::Result<()> {
        let mut buf = [0; 8192];
        loop {
            let n = reader.read(&mut buf).await?;
            if n == 0 {
                return writer.shutdown().await;
            }
            *last.lock().unwrap() = Instant::now();
            writer.write_all(&buf[..n]).await?;
        }
    }
    let (cr, cw) = client.split();
    let (sr, sw) = upstream.split();
    tokio::select! {
        result = async {tokio::try_join!(pipe(cr, sw, &last), pipe(sr, cw, &last))} => result.map(|_| ()),
        _ = async {
            loop {
                let deadline = *last.lock().unwrap() + TCP_IDLE;
                if deadline <= Instant::now() { break; }
                tokio::time::sleep_until(deadline).await;
            }
        } => Ok(()),
    }
}

// A wildcard listener may receive packets to several local addresses. Keep
// replies on the exact address the client contacted, even on a second IP.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Client {
    peer: SocketAddr,
    local: IpAddr,
}

fn receive(
    sock: &UdpSocket,
    buf: &mut [u8],
    info: &mut Vec<u8>,
) -> io::Result<Option<(usize, Client)>> {
    let mut data = [IoSliceMut::new(buf)];
    let msg = socket::recvmsg::<SockaddrStorage>(
        sock.as_raw_fd(),
        &mut data,
        Some(info),
        MsgFlags::empty(),
    )?;
    let Some(from) = msg.address else {
        return Ok(None);
    };
    let peer = if let Some(v4) = from.as_sockaddr_in() {
        SocketAddr::V4((*v4).into())
    } else if let Some(v6) = from.as_sockaddr_in6() {
        SocketAddr::V6((*v6).into())
    } else {
        return Ok(None);
    };
    let local = match msg.cmsgs().next() {
        Some(ControlMessageOwned::Ipv4PacketInfo(v)) => {
            IpAddr::from(v.ipi_spec_dst.s_addr.to_ne_bytes())
        }
        Some(ControlMessageOwned::Ipv6PacketInfo(v)) => IpAddr::from(v.ipi6_addr.s6_addr),
        _ => return Ok(None),
    };
    Ok(Some((msg.bytes, Client { peer, local })))
}

fn reply(sock: &UdpSocket, buf: &[u8], client: Client) -> io::Result<usize> {
    let (v4, v6);
    let control = match client.local {
        IpAddr::V4(ip) => {
            v4 = libc::in_pktinfo {
                ipi_ifindex: 0,
                ipi_spec_dst: libc::in_addr {
                    s_addr: u32::from_ne_bytes(ip.octets()),
                },
                ipi_addr: libc::in_addr { s_addr: 0 },
            };
            ControlMessage::Ipv4PacketInfo(&v4)
        }
        IpAddr::V6(ip) => {
            v6 = libc::in6_pktinfo {
                ipi6_ifindex: 0,
                ipi6_addr: libc::in6_addr {
                    s6_addr: ip.octets(),
                },
            };
            ControlMessage::Ipv6PacketInfo(&v6)
        }
    };
    Ok(socket::sendmsg(
        sock.as_raw_fd(),
        &[IoSlice::new(buf)],
        &[control],
        MsgFlags::empty(),
        Some(&SockaddrStorage::from(client.peer)),
    )?)
}

// Each client has its own connected upstream socket. The OS filters unrelated
// replies. Reuse one packet buffer per listener, even with many clients.
async fn udp(listener: UdpSocket, dest: SocketAddr, slots: Arc<Semaphore>) -> io::Result<()> {
    use futures_util::{stream::FuturesUnordered, StreamExt};
    use tokio::sync::OwnedSemaphorePermit;
    struct Peer {
        sock: Arc<UdpSocket>,
        last: Instant,
        _slot: OwnedSemaphorePermit,
    }
    async fn wait(client: Client, sock: Arc<UdpSocket>, last: Instant) -> Client {
        let _ = tokio::time::timeout_at(last + UDP_IDLE, sock.readable()).await;
        client
    }
    let mut peers = HashMap::<Client, Peer>::new();
    let mut waiting = FuturesUnordered::new();
    let mut buf = vec![0; 65536];
    let mut info = nix::cmsg_space!(libc::in_pktinfo, libc::in6_pktinfo);
    loop {
        tokio::select! {
            request = listener.async_io(Interest::READABLE, || receive(&listener, &mut buf, &mut info)) => {
                let Some((n, client)) = request? else { continue };
                if let std::collections::hash_map::Entry::Vacant(entry) = peers.entry(client) {
                    let Ok(slot) = slots.clone().try_acquire_owned() else { continue };
                    let local = if dest.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
                    let Ok(sock) = UdpSocket::bind(local).await else { continue };
                    if sock.connect(dest).await.is_err() { continue; }
                    let sock = Arc::new(sock);
                    let last = Instant::now();
                    waiting.push(wait(client, sock.clone(), last));
                    entry.insert(Peer {sock, last, _slot: slot});
                }
                let peer = peers.get_mut(&client).unwrap();
                if peer.sock.send(&buf[..n]).await.is_ok() {
                    peer.last = Instant::now();
                }
            }
            Some(client) = waiting.next(), if !waiting.is_empty() => {
                let peer = peers.get_mut(&client).unwrap();
                match peer.sock.try_recv(&mut buf) {
                    Ok(n) => {
                        let _ = listener.async_io(Interest::WRITABLE, || reply(&listener, &buf[..n], client)).await;
                        peer.last = Instant::now();
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock && peer.last.elapsed() < UDP_IDLE => {}
                    Err(_) => {
                        peers.remove(&client);
                        continue;
                    }
                }
                waiting.push(wait(client, peer.sock.clone(), peer.last));
            }
        }
    }
}

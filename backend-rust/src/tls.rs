//! Native HTTPS listener for direct IP/domain panel access with self-signed or CA certificates.
use rustls_pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
use std::{io, net::SocketAddr, path::Path, sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{mpsc, Semaphore},
    task::JoinHandle,
    time::timeout,
};
use tokio_rustls::{
    rustls::{self, ServerConfig},
    server::TlsStream,
    TlsAcceptor,
};

const MAX_INFLIGHT_HANDSHAKES: usize = 64;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

pub struct TlsListener {
    local_addr: SocketAddr,
    rx: mpsc::Receiver<(TlsStream<TcpStream>, SocketAddr)>,
    accept_task: JoinHandle<()>,
}

impl Drop for TlsListener {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

fn load_server_config(cert_path: &Path, key_path: &Path) -> io::Result<Arc<ServerConfig>> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert_path)
        .map_err(|e| io::Error::other(format!("read TLS cert {}: {e}", cert_path.display())))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| io::Error::other(format!("parse TLS cert {}: {e}", cert_path.display())))?;
    if certs.is_empty() {
        return Err(io::Error::other(format!(
            "no certificates found in {}",
            cert_path.display()
        )));
    }
    let key = PrivateKeyDer::from_pem_file(key_path)
        .map_err(|e| io::Error::other(format!("read TLS key {}: {e}", key_path.display())))?;

    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut cfg = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| io::Error::other(format!("TLS protocol versions: {e}")))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| io::Error::other(format!("invalid TLS cert/key pair: {e}")))?;
    // HTTP/1.1 keeps WebSocket upgrades over the same HTTPS listener clean and universal.
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(cfg))
}

async fn bind_public_tcp(port: u16, family: &str) -> io::Result<TcpListener> {
    use nix::sys::socket::{setsockopt, sockopt::Ipv6V6Only};
    use tokio::net::TcpSocket;
    if !matches!(family, "auto" | "ipv4" | "ipv6" | "dual") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid HTTPS address family",
        ));
    }
    if family != "ipv4" {
        let bind = || -> io::Result<TcpListener> {
            let socket = TcpSocket::new_v6()?;
            setsockopt(&socket, Ipv6V6Only, &(family == "ipv6"))?;
            socket.set_reuseaddr(true)?;
            socket.bind(([0u16; 8], port).into())?;
            socket.listen(128)
        };
        match bind() {
            Err(e) if family == "auto" && e.kind() != io::ErrorKind::AddrInUse => (),
            result => return result,
        }
    }
    TcpListener::bind(("0.0.0.0", port)).await
}

impl TlsListener {
    pub async fn bind(port: u16, cert_path: &Path, key_path: &Path) -> io::Result<Self> {
        let cfg = load_server_config(cert_path, key_path)?;
        let family = std::env::var("ARMGUARD_HTTPS_FAMILY").unwrap_or_else(|_| "auto".into());
        let tcp = bind_public_tcp(port, &family).await?;
        let local_addr = tcp.local_addr()?;
        let acceptor = TlsAcceptor::from(cfg);
        let (tx, rx) = mpsc::channel(MAX_INFLIGHT_HANDSHAKES);
        let permits = Arc::new(Semaphore::new(MAX_INFLIGHT_HANDSHAKES));

        let accept_task = tokio::spawn(async move {
            loop {
                let (stream, addr) = match tcp.accept().await {
                    Ok(pair) => pair,
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                };
                let _ = stream.set_nodelay(true);
                let Ok(permit) = permits.clone().try_acquire_owned() else {
                    continue;
                };
                let acceptor = acceptor.clone();
                let tx = tx.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    if let Ok(Ok(tls_stream)) =
                        timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await
                    {
                        let _ = tx.send((tls_stream, addr)).await;
                    }
                });
            }
        });

        Ok(Self {
            local_addr,
            rx,
            accept_task,
        })
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.rx.recv().await {
            Some(pair) => pair,
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        Ok(self.local_addr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};

    #[tokio::test]
    async fn explicit_listener_families() {
        assert!(bind_public_tcp(0, "bad").await.is_err());
        assert!(bind_public_tcp(0, "ipv4")
            .await
            .unwrap()
            .local_addr()
            .unwrap()
            .is_ipv4());
        if std::net::TcpListener::bind("[::1]:0").is_err() {
            return;
        }
        for family in ["ipv6", "dual"] {
            let socket = bind_public_tcp(0, family).await.unwrap();
            let port = socket.local_addr().unwrap().port();
            assert!(tokio::net::TcpStream::connect(("::1", port)).await.is_ok());
            assert_eq!(
                tokio::net::TcpStream::connect(("127.0.0.1", port))
                    .await
                    .is_ok(),
                family == "dual"
            );
        }
    }

    #[tokio::test]
    async fn loads_self_signed_ecdsa_ip_cert_and_binds_listener() {
        let dir = std::env::temp_dir().join(format!("armguard-tls-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let cert = dir.join("panel.crt");
        let key = dir.join("panel.key");
        let ok = Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:prime256v1",
                "-nodes",
                "-days",
                "7",
                "-subj",
                "/CN=ArmGuard Test",
                "-addext",
                "subjectAltName=IP:127.0.0.1,DNS:localhost",
                "-keyout",
            ])
            .arg(&key)
            .arg("-out")
            .arg(&cert)
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            let listener = TlsListener::bind(0, &cert, &key).await.expect("bind TLS");
            assert!(listener.local_addr.port() > 0);
        }
        let _ = fs::remove_dir_all(&dir);
    }
}

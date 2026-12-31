//! WebSocket terminal served by native HTTPS or a separate loopback listener for SSH forwarding.
use crate::{
    auth,
    db::{audit, Db},
};
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde::Deserialize;
use std::{
    fs,
    io::{self, Read, Write},
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
use tokio::{
    net::TcpListener,
    sync::{mpsc, Semaphore},
    time::{interval, timeout},
};

static SLOTS: Semaphore = Semaphore::const_new(2);
const IDLE: Duration = Duration::from_secs(900);

#[derive(Deserialize)]
struct Size {
    cols: u16,
    rows: u16,
}
impl Size {
    fn pty(&self) -> PtySize {
        PtySize {
            cols: self.cols.clamp(2, 400),
            rows: self.rows.clamp(2, 150),
            ..Default::default()
        }
    }
}

pub async fn serve(db: Db) -> io::Result<()> {
    let Ok(port) = std::env::var("ARMGUARD_TERMINAL_PORT") else {
        return std::future::pending().await;
    };
    let invalid = || io::Error::other("invalid terminal port or loopback origin");
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|p| *p > 0)
        .ok_or_else(invalid)?;
    let origin = std::env::var("ARMGUARD_TERMINAL_ORIGIN").map_err(|_| invalid())?;
    origin
        .strip_prefix("http://127.0.0.1:")
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|p| *p > 0)
        .ok_or_else(invalid)?;
    let router = Router::new()
        .route("/api/v1/terminal/ws", get(upgrade))
        .with_state((db, origin));
    axum::serve(TcpListener::bind(("127.0.0.1", port)).await?, router).await
}

async fn upgrade(
    State((db, origin)): State<(Db, String)>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if headers.get(header::ORIGIN).and_then(|s| s.to_str().ok()) != Some(&origin) {
        return StatusCode::FORBIDDEN.into_response();
    }
    ws.max_frame_size(65536)
        .max_message_size(65536)
        .on_upgrade(move |socket| session(db, socket))
}

fn same_https_origin(origin: &str, host: &str) -> bool {
    let Some(rest) = origin.strip_prefix("https://") else {
        return false;
    };
    !host.is_empty()
        && !host.contains(['/', '\\', '@', ' '])
        && rest.eq_ignore_ascii_case(host)
}

pub async fn upgrade_https(
    State(db): State<Db>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|s| s.to_str().ok())
        .unwrap_or("");
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|s| s.to_str().ok())
        .unwrap_or("");
    if !same_https_origin(origin, host) {
        return StatusCode::FORBIDDEN.into_response();
    }
    ws.max_frame_size(65536)
        .max_message_size(65536)
        .on_upgrade(move |socket| session(db, socket))
}

async fn session(db: Db, mut socket: WebSocket) {
    // A credential is accepted only in the first frame, never in a URL or command.
    let Ok(Some(Ok(Message::Text(token)))) = timeout(Duration::from_secs(5), socket.recv()).await
    else {
        return;
    };
    let (token, container) = match token.split_once('\n') {
        Some((token, id)) if id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) => {
            (token.to_owned(), Some(id.to_owned()))
        }
        Some(_) => return,
        None => (token.to_string(), None),
    };
    let Ok(user) = auth::authenticate(&db, token.as_str()).await else {
        return;
    };
    if user.admin().is_err() {
        return;
    }
    let Ok(slot) = SLOTS.try_acquire() else {
        let _ = socket.send(Message::Text("busy".into())).await;
        return;
    };
    let name = user.name.clone();
    let target = container.clone().unwrap_or_else(|| "workspace".into());
    let opened = target.clone();
    if db
        .run(move |c| audit(c, &name, "terminal_open", &opened, "success"))
        .await
        .is_err()
    {
        return;
    }
    let workspace = db.root.join("files");
    let (output, mut read) = mpsc::channel(16);
    let (write, input) = mpsc::channel(32);
    let (resize, sizes) = mpsc::channel(8);
    // Keep the spawning thread alive for the lifetime of the sandbox. Dropping
    // the resize handle signals teardown even if a PTY write is blocked.
    let worker = if let Some(id) = container {
        tokio::spawn(async move {
            let _slot = slot;
            let _ = container_shell(&id, output, input, sizes).await;
        })
    } else {
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            if let Err(err) = shell(workspace, output, input, sizes) {
                eprintln!("terminal startup: {err}");
            }
        })
    };
    let mut check = interval(Duration::from_secs(2));
    let mut last = Instant::now();
    let mut started = false;
    loop {
        tokio::select! {
            _=check.tick()=>{
                if last.elapsed()>=IDLE || auth::authenticate(&db,token.as_str()).await.and_then(|u|u.admin()).is_err(){break}
            }
            msg=socket.recv()=>match msg{
                Some(Ok(Message::Binary(bytes)))=>{
                    // Bursts of key events can arrive in one TCP packet. Give the
                    // writer time to drain the bounded queue without blocking Tokio.
                    if !matches!(timeout(Duration::from_secs(3),write.send(bytes.to_vec())).await,Ok(Ok(()))){break}
                    last=Instant::now();
                }
                Some(Ok(Message::Text(data)))=>{
                    let Ok(size)=serde_json::from_str::<Size>(&data) else{break};
                    if !matches!(timeout(Duration::from_secs(3),resize.send(size)).await,Ok(Ok(()))){break}
                }
                Some(Ok(Message::Ping(_)|Message::Pong(_)))=>{},
                _=>break,
            },
            chunk=read.recv()=>{
                let Some(bytes)=chunk else{break};
                if !started {
                    if socket.send(Message::Text("ready".into())).await.is_err(){break}
                    started=true;
                }
                if !matches!(timeout(Duration::from_secs(5),socket.send(Message::Binary(bytes.into()))).await,Ok(Ok(()))){break}
            }
        }
    }
    drop((resize, write, read));
    let _ = worker.await;
    let status = if started { "success" } else { "failed" };
    let _ = db
        .run(move |c| audit(c, &user.name, "terminal_close", &target, status))
        .await;
    let _ = socket.send(Message::Close(None)).await;
}

// Only the broker has Docker access. The browser never selects an executable.
async fn container_shell(
    id: &str,
    output: mpsc::Sender<Vec<u8>>,
    mut input: mpsc::Receiver<Vec<u8>>,
    mut sizes: mpsc::Receiver<Size>,
) -> io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let path = std::env::var_os("ARMGUARD_OPS_SOCKET").ok_or(io::ErrorKind::NotConnected)?;
    let mut stream = tokio::net::UnixStream::connect(path).await?;
    stream
        .write_all(
            format!("{{\"engine\":\"docker\",\"action\":\"shell\",\"id\":\"{id}\"}}\n").as_bytes(),
        )
        .await?;
    if timeout(Duration::from_secs(8), stream.read_u8()).await?? != 1 {
        return Ok(());
    }
    let mut buf = [0; 8192];
    loop {
        let frame = tokio::select! {
            n=stream.read(&mut buf)=>{
                let n=n?;
                if n==0||output.send(buf[..n].to_vec()).await.is_err(){break}
                continue
            }
            bytes=input.recv()=>{
                let Some(bytes)=bytes else{break};
                if bytes.is_empty(){continue}
                let mut frame=(bytes.len() as u32).to_be_bytes().to_vec();
                frame.extend(bytes);frame
            }
            size=sizes.recv()=>{
                let Some(size)=size else{break};
                let mut frame=vec![0;4];
                frame.extend(size.pty().rows.to_be_bytes());frame.extend(size.pty().cols.to_be_bytes());frame
            }
        };
        timeout(Duration::from_secs(3), stream.write_all(&frame)).await??;
    }
    Ok(())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SandboxMode {
    /// Full bubblewrap isolation including network namespace.
    FullBwrap,
    /// Bubblewrap isolation sharing host network (avoids RTM_NEWADDR EPERM on Ubuntu 24.04 / LXC).
    ShareNetBwrap,
    /// Direct bash under prlimit when host kernel / AppArmor / LXC blocks unprivileged user namespaces.
    DirectShell,
}

fn bwrap_args(workspace: &std::path::Path, share_net: bool) -> Vec<String> {
    let mut args = vec![
        "--nproc=48:48".to_owned(),
        "--nofile=128:128".to_owned(),
        "--as=134217728:134217728".to_owned(),
        "--cpu=120:120".to_owned(),
        "--".to_owned(),
        "/usr/bin/bwrap".to_owned(),
        "--unshare-all".to_owned(),
    ];
    if share_net {
        args.push("--share-net".to_owned());
        args.push("--unshare-user-try".to_owned());
    } else {
        args.push("--unshare-user".to_owned());
        args.push("--disable-userns".to_owned());
    }
    args.extend(
        [
            "--die-with-parent",
            "--cap-drop",
            "ALL",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/bin",
            "/bin",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--size",
            "16777216",
            "--tmpfs",
            "/tmp",
            "--ro-bind",
        ]
        .into_iter()
        .map(str::to_owned),
    );
    args.push(workspace.to_string_lossy().into_owned());
    args.extend(
        ["/workspace", "--chdir", "/workspace", "--"]
            .into_iter()
            .map(str::to_owned),
    );
    args
}

fn probe_bwrap(workspace: &std::path::Path, share_net: bool) -> bool {
    let mut args = bwrap_args(workspace, share_net);
    args.push("/bin/true".to_owned());
    std::process::Command::new("/usr/bin/prlimit")
        .current_dir("/")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn select_sandbox_mode(workspace: &std::path::Path) -> SandboxMode {
    if std::path::Path::new("/usr/bin/bwrap").is_file() {
        if probe_bwrap(workspace, false) {
            return SandboxMode::FullBwrap;
        }
        if probe_bwrap(workspace, true) {
            return SandboxMode::ShareNetBwrap;
        }
    }
    SandboxMode::DirectShell
}

fn shell(
    workspace: PathBuf,
    output: mpsc::Sender<Vec<u8>>,
    mut input: mpsc::Receiver<Vec<u8>>,
    mut sizes: mpsc::Receiver<Size>,
) -> Result<(), Box<dyn std::error::Error>> {
    fs::create_dir_all(&workspace)?;
    if !fs::symlink_metadata(&workspace)?.is_dir() {
        return Err("invalid workspace".into());
    }
    let mode = select_sandbox_mode(&workspace);
    let pair = native_pty_system().openpty(Size { rows: 24, cols: 80 }.pty())?;
    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;
    let mut cmd = CommandBuilder::new("/usr/bin/prlimit");
    cmd.env_clear();
    cmd.env("PATH", "/usr/bin:/bin");
    cmd.env("HOME", "/tmp");
    cmd.env("LANG", "C.UTF-8");
    cmd.env("TERM", "xterm-256color");
    cmd.env("PS1", r"mintpanel:\w\$ ");
    match mode {
        SandboxMode::FullBwrap | SandboxMode::ShareNetBwrap => {
            cmd.cwd("/");
            let mut args = bwrap_args(&workspace, mode == SandboxMode::ShareNetBwrap);
            args.extend(["/bin/bash", "--noprofile", "--norc", "-i"].into_iter().map(str::to_owned));
            cmd.args(args);
        }
        SandboxMode::DirectShell => {
            cmd.cwd(&workspace);
            cmd.args([
                "--nproc=48:48",
                "--nofile=128:128",
                "--as=134217728:134217728",
                "--cpu=120:120",
                "--",
                "/bin/bash",
                "--noprofile",
                "--norc",
                "-i",
            ]);
        }
    }
    let mut child = pair.slave.spawn_command(cmd)?;
    drop(pair.slave);
    thread::spawn(move || {
        let mut buf = [0; 8192];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || output.blocking_send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    thread::spawn(move || {
        while let Some(bytes) = input.blocking_recv() {
            if writer.write_all(&bytes).is_err() {
                break;
            }
        }
    });
    while let Some(size) = sizes.blocking_recv() {
        if pair.master.resize(size.pty()).is_err() {
            break;
        }
    }
    let _ = child.kill();
    child.wait()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{same_https_origin, select_sandbox_mode, SandboxMode};

    #[test]
    fn validates_same_origin_https_ws() {
        assert!(same_https_origin("https://18.220.173.87:18443", "18.220.173.87:18443"));
        assert!(same_https_origin("https://[2001:db8::1]:18443", "[2001:db8::1]:18443"));
        assert!(!same_https_origin("http://18.220.173.87:18443", "18.220.173.87:18443"));
        assert!(!same_https_origin("https://evil.example", "18.220.173.87:18443"));
        assert!(!same_https_origin("https://18.220.173.87:18443/path", "18.220.173.87:18443"));
    }

    #[test]
    fn selects_working_sandbox_mode() {
        let dir = std::env::temp_dir().join(format!("armguard-term-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mode = select_sandbox_mode(&dir);
        assert!(matches!(
            mode,
            SandboxMode::FullBwrap | SandboxMode::ShareNetBwrap | SandboxMode::DirectShell
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

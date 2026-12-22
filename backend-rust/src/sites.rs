use crate::{
    auth::{secret, User},
    databases::valid_name,
    db::{audit, Db},
    error::{ok, Api, Error},
};
use axum::{
    extract::{Path, State},
    http::StatusCode as S,
    Extension, Json,
};
use serde::Deserialize;
use serde_json::json;
use std::{fs, io, path::Path as FsPath};
use tokio::process::{Child, Command};

const NGINX: &str = r#"daemon off;
master_process off;
worker_processes 1;
error_log stderr warn;
pid nginx.pid;
events { worker_connections 128; }
http {
    access_log off;
    client_body_temp_path tmp/body;
    proxy_temp_path tmp/proxy;
    fastcgi_temp_path tmp/fastcgi;
    uwsgi_temp_path tmp/uwsgi;
    scgi_temp_path tmp/scgi;
    server {
        listen 127.0.0.1:PORT;
        root sites;
        default_type text/html;
        charset utf-8;
        add_header Content-Security-Policy "sandbox; default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'" always;
        add_header X-Content-Type-Options nosniff always;
        add_header Cache-Control no-store always;
        location ~ ^/[a-zA-Z0-9_-]+\.html$ { try_files $uri =404; }
        location / { return 404; }
    }
}
"#;

pub async fn launch(root: &FsPath) -> io::Result<Option<Child>> {
    let Some(exe) = std::env::var_os("ARMGUARD_NGINX") else {
        return Ok(None);
    };
    let port = std::env::var("ARMGUARD_PREVIEW_PORT")
        .unwrap_or_else(|_| "18090".into())
        .parse::<u16>()
        .map_err(io::Error::other)?;
    fs::create_dir_all(root.join("sites"))?;
    fs::create_dir_all(root.join("tmp"))?;
    fs::write(
        root.join("nginx.conf"),
        NGINX.replace("PORT", &port.to_string()),
    )?;
    let mut cmd = Command::new(&exe);
    cmd.current_dir(root)
        .args(["-p", "./", "-e", "stderr", "-c", "nginx.conf"])
        .kill_on_drop(true);
    if !cmd.arg("-t").status().await?.success() {
        return Err(io::Error::other("Nginx configuration rejected"));
    }
    let child = Command::new(exe)
        .current_dir(root)
        .args(["-p", "./", "-e", "stderr", "-c", "nginx.conf"])
        .kill_on_drop(true)
        .spawn()?;
    Ok(Some(child))
}
#[derive(Deserialize)]
pub struct Site {
    name: String,
    html: String,
}
fn ensure(name: &str) -> crate::error::Result<()> {
    if std::env::var_os("ARMGUARD_NGINX").is_none() {
        return Err(Error(S::SERVICE_UNAVAILABLE, "未配置预览服务"));
    }
    if !valid_name(name) {
        return Err(Error::invalid("请使用英文字母、数字、下划线或短横线"));
    }
    Ok(())
}
pub async fn list(State(db): State<Db>, Extension(user): Extension<User>) -> Api {
    user.admin()?;
    ensure("list")?;
    let mut entries = tokio::fs::read_dir(db.root.join("sites")).await?;
    let mut sites = vec![];
    while let Some(entry) = entries.next_entry().await? {
        if let Some(name) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.strip_suffix(".html"))
            .filter(|n| valid_name(n))
        {
            sites.push(json!({"name":name,"path":format!("/{name}.html")}));
        }
    }
    ok(json!({"list":sites}))
}
pub async fn publish(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Json(site): Json<Site>,
) -> Api {
    user.admin()?;
    ensure(&site.name)?;
    if site.html.trim().is_empty() || site.html.len() > 48 * 1024 {
        return Err(Error::invalid("请提供 48 KiB 以内的页面内容"));
    }
    let dir = db.root.join("sites");
    let target = dir.join(format!("{}.html", site.name));
    let tmp = dir.join(secret());
    let result = tokio::task::spawn_blocking(move || {
        let copy = || -> io::Result<()> {
            fs::write(&tmp, site.html)?;
            fs::File::open(&tmp)?.sync_all()?;
            fs::hard_link(&tmp, target)?;
            Ok(())
        };
        let result = copy();
        let _ = fs::remove_file(tmp);
        result
    })
    .await
    .map_err(Error::internal)?;
    let status = if result.is_ok() { "success" } else { "failed" };
    db.run(move |c| audit(c, &user.name, "site_publish", &site.name, status))
        .await?;
    result.map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            Error(S::CONFLICT, "页面已存在，请先下线")
        } else {
            e.into()
        }
    })?;
    ok(json!(null))
}
pub async fn unpublish(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Path(name): Path<String>,
) -> Api {
    user.admin()?;
    ensure(&name)?;
    let file = db.root.join("sites").join(format!("{name}.html"));
    let archived = db.root.join(format!("archived-{name}-{}.html", secret()));
    tokio::fs::rename(file, archived).await.map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            Error(S::NOT_FOUND, "页面不存在")
        } else {
            e.into()
        }
    })?;
    db.run(move |c| audit(c, &user.name, "site_unpublish", &name, "success"))
        .await?;
    ok(json!(null))
}

//! Fixed, read-only Linux diagnostics. No shell, user-supplied arguments or elevated privileges.
use crate::{
    auth::User,
    db::{audit, Db},
    error::{ok, Api, Error},
};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    Extension,
};
use serde_json::json;
use std::{process::Stdio, time::Duration};

pub async fn run(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Path(name): Path<String>,
) -> Api {
    user.admin()?;
    let (program, args): (&str, &[&str]) = match name.as_str() {
        "uname" => ("/usr/bin/uname", &["-srm"]),
        "uptime" => ("/usr/bin/uptime", &[]),
        "free" => ("/usr/bin/free", &["-h"]),
        "df" => ("/usr/bin/df", &["-h", "/"]),
        _ => return Err(Error::invalid("不支持的诊断命令")),
    };
    let output = tokio::process::Command::new(program)
        .args(args)
        .env_clear()
        .env("LANG", "C")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let result = tokio::time::timeout(Duration::from_secs(4), output).await;
    let success = matches!(&result,Ok(Ok(r)) if r.status.success());
    let status = if success { "success" } else { "failed" };
    db.run(move |c| audit(c, &user.name, "diagnose", &name, status))
        .await?;
    let data = result.map_err(|_| Error(StatusCode::GATEWAY_TIMEOUT, "诊断超时"))??;
    if !success {
        return Err(Error(StatusCode::BAD_GATEWAY, "系统命令执行失败"));
    }
    ok(json!({"output":String::from_utf8_lossy(&data.stdout)}))
}

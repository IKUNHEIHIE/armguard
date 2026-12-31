//! Track the existing systemd updater across restarts without re-running setup.
use super::{module_jobs::dispatch, Db, Error, Result, Task};
use crate::hosting_protocol::Admin;
use serde_json::json;
use std::time::Duration;

fn task(version: &str) -> Task {
    Task {
        kind: "panel_update".into(),
        label: version.to_owned(),
        action: "host_panel_update".into(),
        target: Some(version.to_owned()),
        conflict: "已有面板升级任务，请在任务中心查看",
    }
}

pub(super) async fn submit(db: Db, owner: String, mut req: Admin) -> Result<i64> {
    let version = req.name.clone();
    if version.len() > 32
        || version.split('.').count() != 3
        || !version
            .split('.')
            .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        || req.target.len() != 64
        || !req.target.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(Error::invalid("请重新检查升级版本和校验值"));
    }
    task(&version)
        .start(db, owner, move |id| async move {
            req.path = id.to_string();
            dispatch(req).await?;
            monitor(version).await
        })
        .await
}

pub(crate) fn resume_update(db: Db, owner: String, id: i64, version: String) {
    tokio::spawn(task(&version).run(db, owner, id, move |_| monitor(version)));
}

async fn monitor(version: String) -> std::result::Result<String, String> {
    let mut errors = 0;
    // During service replacement the management socket may be briefly unavailable.
    for _ in 0..450 {
        tokio::time::sleep(Duration::from_secs(4)).await;
        match dispatch(json!({"op":"update_status"})).await {
            Ok(reply) if reply.data["state"] == "running" => errors = 0,
            Ok(reply) if reply.data["version"] == version => {
                if reply.data["state"] == "success" && version == env!("CARGO_PKG_VERSION") {
                    return Ok("面板升级完成".into());
                }
                return Err("升级未完成，请核对当前版本和 armguard-online-update 日志".into());
            }
            _ => {
                errors += 1;
                if errors >= 6 {
                    break;
                }
            }
        }
    }
    Err("未能确认升级结果，请在设置中核对版本和升级日志".into())
}

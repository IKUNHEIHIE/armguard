//! A single durable job for each store operation; the worker survives browser disconnects.
use super::{audit, send, Db, Error, Reply, Result, S};
use crate::hosting_protocol::Admin;
use rusqlite::params;
use serde_json::json;
use std::time::Duration;

pub(super) async fn submit(db: Db, owner: String, req: Admin) -> Result<i64> {
    let app = match req.name.as_str() {
        "web" => "Nginx",
        "mariadb" => "MariaDB",
        "pgsql" => "PostgreSQL",
        "docker" => "Docker",
        _ => return Err(Error::invalid("未知基础应用")),
    };
    let (verb, expected) = match (req.op.as_str(), req.scope.as_str()) {
        ("initialize", _) => ("安装或修复", "done"),
        ("module_change", "check")
            if matches!(req.name.as_str(), "web" | "docker" | "mariadb" | "pgsql") =>
        {
            ("检查更新", "checked")
        }
        ("module_change", "apply")
            if matches!(req.name.as_str(), "web" | "docker" | "mariadb" | "pgsql") =>
        {
            ("切换版本", "updated")
        }
        ("module_change", "config" | "revert")
            if matches!(req.name.as_str(), "mariadb" | "pgsql") =>
        {
            (
                if req.scope == "config" {
                    "保存数据库设置"
                } else {
                    "恢复上次设置"
                },
                "",
            )
        }
        ("module_service", "start") => ("启动", ""),
        ("module_service", "stop") if matches!(req.name.as_str(), "mariadb" | "pgsql") => {
            ("停止", "")
        }
        ("module_service", "restart") if matches!(req.name.as_str(), "mariadb" | "pgsql") => {
            ("重启", "")
        }
        _ => return Err(Error::invalid("该应用不支持此操作")),
    };
    let label = format!("{app} · {verb}");
    let action = format!("host_{}", req.op);
    // Reserve the same slot as the shared systemd installer before dispatch.
    tokio::spawn(async move{
        let user=owner.clone();
        let detail=label.clone();
        let id=db.run(move|c|{
            if c.execute("INSERT INTO jobs(kind,owner,stage,detail) VALUES('module',?,'running',?) ON CONFLICT DO NOTHING",params![user,detail])?!=1{
                return Err(Error(S::CONFLICT,"已有基础应用任务，请在任务中心查看"))
            }
            Ok(c.last_insert_rowid())
        }).await?;
        tokio::spawn(async move{
            let result=execute(req,expected).await;
            let (stage,status,message)=match result{
                Ok(())=>("done","success","已完成".to_owned()),
                Err(error)=>("failed","failed",error),
            };
            if let Err(e)=db.run(move|c|{
                let tx=c.transaction()?;
                tx.execute("UPDATE jobs SET stage=?,detail=?,finished_at=unixepoch() WHERE id=?",params![stage,format!("{label} · {message}"),id])?;
                audit(&tx,&owner,&action,&format!("{label} · #{id}"),status)?;
                tx.commit()?;
                Ok(())
            }).await{eprintln!("module task {id}: {e:?}")}
        });
        Ok::<_,Error>(id)
    }).await.map_err(Error::internal)?
}

async fn dispatch(
    req: impl serde::Serialize + Send + 'static,
) -> std::result::Result<Reply, String> {
    let reply = tokio::task::spawn_blocking(move || send("ARMGUARD_ADMIN_SOCKET", &req, 200))
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or("管理服务未响应，请核对应用状态")?;
    if reply.code != 0 {
        return Err(reply.message);
    }
    Ok(reply)
}

async fn execute(req: Admin, expected: &str) -> std::result::Result<(), String> {
    let name = req.name.clone();
    let reply = dispatch(req).await?;
    if expected.is_empty() || reply.data["ready"] == true {
        return Ok(());
    }
    for _ in 0..410 {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let progress = dispatch(json!({"op":"module_progress"})).await?;
        if progress.data["running"] == true {
            continue;
        }
        let (app, phase) = progress.data["last"]
            .as_str()
            .and_then(|s| s.split_once(' '))
            .unwrap_or_default();
        if app != name {
            return Err("维护结果已变化，请核对应用状态".into());
        }
        if phase == expected {
            return Ok(());
        }
        return Err(failure_hint(app, phase).into());
    }
    Err("任务超时，请核对应用状态".into())
}

pub(super) fn failure_hint(app: &str, phase: &str) -> &'static str {
    match phase {
        "apt_index" => "APT 索引刷新失败，请检查网络、软件源和包管理锁后重试",
        "packages" => "APT 安装未完成，请检查磁盘空间和包管理日志，刷新商店核对安装状态",
        "locked" => "已有维护任务，请稍后重试",
        "nginx" => "请检查 Nginx 配置及端口占用",
        "domain" => "请核对面板保护域名",
        "existing" => "检测到已有数据库或端口占用，为避免覆盖未执行安装",
        "native_port" if app == "mariadb" => "请检查 TCP 3306 是否被占用，确认端口空闲后重新安装",
        "native_port" => "请检查 TCP 5432 是否被占用，确认端口空闲后重新安装",
        "native_files" => "数据库程序或数据目录缺失，请核对 APT 安装状态和数据挂载，勿直接新建空目录",
        "native_ops" => "数据库管理服务未就绪，请检查 armguard-ops.socket 后在商店点修复",
        "native_cluster" => "请用 pg_lsclusters 核对 PostgreSQL 16 或更高版本的 main 集群、5432 端口及所有者 postgres",
        "native_start" if app == "mariadb" => "MariaDB 启动失败，请检查 3306 端口和 journalctl -u mariadb 的日志后重试修复",
        "native_start" => "PostgreSQL 启动失败，请用 pg_lsclusters 核对 main 集群的状态和日志后重试修复",
        "native_access" => "数据库已执行启动操作，但本机连接或授权失败。请检查本地认证和 armguard-init 日志后重试修复",
        "native" => "原生数据库配置未完成，请检查 journalctl -u armguard-init 后重试修复",
        "engine" => "请检查镜像下载、内存和已存在的容器",
        "upgrade" => "更新未完成，请核对已装版本、软件源和服务日志",
        "version" => "软件源版本已变化，请重新检查更新",
        "rolled_back" => "更新失败，已恢复原版本",
        "rollback_failed" => "自动恢复失败，请通过 SSH 检查 Nginx",
        "compose" => "请安装匹配的 Compose v2",
        "docker" => "请检查 Docker 服务及其管理套接字",
        "vault" => "请检查加密存储配置",
        "running" => "维护进程已停止，请刷新商店核对状态并查看 journalctl -u armguard-init",
        _ => "操作未完成，请检查 journalctl -u armguard-init",
    }
}

#[cfg(test)]
mod tests {
    use super::failure_hint;

    #[test]
    fn database_recovery_matches_failed_step() {
        for (app, port, command) in [
            ("mariadb", "3306", "journalctl -u mariadb"),
            ("pgsql", "5432", "pg_lsclusters"),
        ] {
            assert!(failure_hint(app, "native_port").contains(port));
            assert!(failure_hint(app, "native_start").contains(command));
            assert_ne!(
                failure_hint(app, "packages"),
                failure_hint(app, "apt_index")
            );
            assert!(failure_hint(app, "native_access").contains("本机连接"));
            assert!(failure_hint(app, "native_files").contains("数据挂载"));
        }
    }
}

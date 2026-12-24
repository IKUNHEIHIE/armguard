use crate::{
    auth::{secret, User},
    db::{audit, Db},
    error::{ok, Api, Error, Result},
    ops_protocol::{name_valid, Request},
    vault,
};
use axum::{extract::State, http::StatusCode, Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{fs, path::Path};
static TRANSFER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
fn unavailable(msg: &'static str) -> Error {
    Error(StatusCode::BAD_GATEWAY, msg)
}
fn busy() -> Error {
    Error(StatusCode::CONFLICT, "异地存储传输中，请稍后重试")
}
pub async fn list(Extension(user): Extension<User>) -> Api {
    user.admin()?;
    let guard = TRANSFER.try_acquire().map_err(|_| busy())?;
    let data = tokio::task::spawn_blocking(move || {
        let _guard = guard;
        vault::list()
    })
    .await
    .map_err(Error::internal)?
    .map_err(unavailable)?;
    ok(data)
}
async fn database(engine: String, name: String, id: String, action: &str) -> Result<Value> {
    let reply = crate::operations::invoke(Request {
        engine,
        name: Some(name),
        id: Some(id),
        action: action.into(),
        ..Default::default()
    })
    .await?;
    if reply.code != 0 {
        return Err(unavailable("数据库异地传输失败，请检查运维服务配置与备份"));
    }
    Ok(reply.data)
}
pub async fn send(db: &Db, engine: String, name: String, file: String) -> Result<()> {
    let _guard = TRANSFER.acquire().await.map_err(Error::internal)?;
    if matches!(engine.as_str(), "mariadb" | "pgsql" | "mysql" | "postgres") {
        return database(engine, name, file, "export").await.map(|_| ());
    }
    upload_local(db, engine, name, file).await
}
async fn upload_local(db: &Db, engine: String, name: String, file: String) -> Result<()> {
    if Path::new(&file).file_name().and_then(|f| f.to_str()) != Some(&file) {
        return Err(Error::invalid("文件名错误"));
    }
    let (folder, name) = if engine == "panel" {
        (db.root.join("backups"), "panel".to_owned())
    } else if engine == "site" {
        (db.root.join("site-copies"), name)
    } else {
        (db.root.join("databases/backups").join(&name), name)
    };
    tokio::task::spawn_blocking(move || vault::upload(&folder.join(file), &engine, &name))
        .await
        .map_err(Error::internal)?
        .map_err(unavailable)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    engine: String,
    name: String,
    id: String,
}
pub async fn publish(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Json(item): Json<Item>,
) -> Api {
    user.admin()?;
    let Item { engine, name, id } = item;
    let file = match engine.as_str() {
        "sqlite" if crate::databases::valid_name(&name) && vault::valid_id(&id) => {
            format!("{id}.db")
        }
        "site" if crate::hosting_protocol::domain_valid(&name) && vault::valid_id(&id) => {
            let expected = name.clone();
            let path = crate::hosting::copy_path(&db.root.join("site-copies"), &id);
            tokio::task::spawn_blocking(move || {
                if !crate::hosting::copy_header(&path).is_ok_and(|(s, _)| s["domain"] == expected) {
                    return Err(Error::invalid("网站与备份不匹配"));
                }
                Ok(path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned())
            })
            .await
            .map_err(Error::internal)??
        }
        "panel"
            if name == "panel"
                && id
                    .strip_suffix(".sqlite3")
                    .and_then(|s| s.rsplit_once('-'))
                    .is_some_and(|(prefix, digest)| {
                        vault::valid_id(digest)
                            && (prefix == "recovered"
                                || prefix.strip_prefix("panel-").is_some_and(|n| {
                                    !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
                                }))
                    }) =>
        {
            id
        }
        _ => return Err(Error::invalid("请选择本地备份版本")),
    };
    if !vault::ready() {
        return Err(Error::invalid("请先设置加密异地存储"));
    }
    let guard = TRANSFER.try_acquire().map_err(|_| busy())?;
    tokio::spawn(async move {
        let _guard = guard;
        let label = format!("{engine} · {name}");
        let result = upload_local(&db, engine, name, file).await;
        let status = if result.is_ok() { "success" } else { "failed" };
        db.run(move |c| audit(c, &user.name, "vault_publish", &label, status))
            .await?;
        result?;
        ok(json!({"verified":true}))
    })
    .await
    .map_err(Error::internal)?
}
pub async fn recover(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Json(item): Json<Item>,
) -> Api {
    user.admin()?;
    let Item { engine, name, id } = item;
    if !vault::valid_id(&id)
        || !match engine.as_str() {
            "panel" => name == "panel",
            "site" => crate::hosting_protocol::domain_valid(&name),
            "sqlite" => crate::databases::valid_name(&name),
            "mariadb" | "pgsql" | "mysql" | "postgres" => name_valid(&name),
            _ => false,
        }
    {
        return Err(Error::invalid("异地版本参数错误"));
    }
    let guard = TRANSFER.try_acquire().map_err(|_| busy())?;
    tokio::spawn(async move {
        let _guard = guard;
        let target = format!("{engine} · {name}");
        let result = if matches!(engine.as_str(), "mariadb" | "pgsql" | "mysql" | "postgres") {
            database(engine, name, id, "import").await
        } else {
            let (dir, key) = if engine == "panel" {
                (
                    db.root.join("backups"),
                    format!("recovered-{}.sqlite3", secret()),
                )
            } else if engine == "site" {
                (db.root.join("site-copies"), format!("{}.agsite", secret()))
            } else {
                (
                    db.root.join("databases/backups").join(&name),
                    format!("{}.db", secret()),
                )
            };
            tokio::task::spawn_blocking(move || -> Result<Value> {
                fs::create_dir_all(&dir)?;
                let temp = dir.join(&key).with_extension("tmp");
                vault::download(&temp, &engine, &name, &id).map_err(unavailable)?;
                if engine == "site" {
                    let valid = crate::hosting::copy_header(&temp)
                        .is_ok_and(|(data, _)| data["domain"] == name);
                    if !valid {
                        let _ = fs::remove_file(&temp);
                        return Err(Error::invalid("网站备份与域名不匹配"));
                    }
                }
                fs::rename(&temp, dir.join(&key))?;
                Ok(json!({"id":key}))
            })
            .await
            .map_err(Error::internal)?
        };
        let status = if result.is_ok() { "success" } else { "failed" };
        db.run(move |c| audit(c, &user.name, "vault_restore", &target, status))
            .await?;
        ok(result?)
    })
    .await
    .map_err(Error::internal)?
}

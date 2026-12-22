use crate::{
    auth::User,
    error::{ok, Api, Error},
};
use axum::{http::StatusCode, Extension};
use serde_json::{json, Value};

const UNAVAILABLE: Error = Error(
    StatusCode::SERVICE_UNAVAILABLE,
    "Docker 数据未就绪或已过期，请检查采集服务",
);
pub async fn containers(Extension(user): Extension<User>) -> Api {
    user.admin()?;
    let file = tokio::fs::File::open("/run/armguard-inventory/containers.jsonl")
        .await
        .map_err(|_| UNAVAILABLE)?;
    let meta = file.metadata().await?;
    let age = meta
        .modified()?
        .elapsed()
        .map_err(|_| UNAVAILABLE)?
        .as_secs();
    if age > 45 || meta.len() > 2 * 1024 * 1024 {
        return Err(UNAVAILABLE);
    }
    let mut text = String::new();
    use tokio::io::AsyncReadExt;
    let mut file = file;
    file.read_to_string(&mut text).await?;
    let rows = text
        .lines()
        .map(serde_json::from_str)
        .collect::<serde_json::Result<Vec<Value>>>()
        .map_err(Error::internal)?;
    ok(json!({"list":rows,"age_seconds":age}))
}

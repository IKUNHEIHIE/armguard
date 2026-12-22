//! Manager-owned workspace. Only these handlers can change its directory tree.
//! The terminal sees it as a read-only mount. Serialise path checks and mutations.
use crate::{
    auth::{secret, User},
    db::{audit, Db},
    error::{ok, Api, Error, Result},
};
use axum::{
    body::Body,
    extract::{Query, State},
    http::{header, StatusCode as S},
    response::{IntoResponse, Response},
    Extension, Json,
};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};
use tokio::{io::AsyncWriteExt, sync::Mutex};
use tokio_util::io::ReaderStream;

static WORKSPACE: Mutex<()> = Mutex::const_new(());
const CONFLICT: Error = Error(S::CONFLICT, "目标已存在或文件已更新，请刷新后重试");
const MISSING: Error = Error(S::NOT_FOUND, "文件或目录不存在");
const INVALID: Error = Error(S::BAD_REQUEST, "路径无效或包含链接");
const MAX_TEXT: usize = 48 * 1024;
const MAX_UPLOAD: usize = 64 * 1024 * 1024;
#[derive(Deserialize, Default)]
pub struct Name {
    #[serde(default)]
    path: String,
}
#[derive(Deserialize)]
pub struct Edit {
    path: String,
    content: String,
    revision: Option<String>,
}
#[derive(Deserialize)]
pub struct Operation {
    action: String,
    path: String,
    target: Option<String>,
}

#[path = "zipfiles.rs"]
mod zipfiles;
pub use zipfiles::batch;
#[path = "chunks.rs"]
mod chunks;
pub use chunks::chunk;

fn valid(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name.len() <= 200
        && !name.starts_with(".ag-")
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

pub(crate) fn resolve(root: &Path, name: &str, create: bool) -> Result<PathBuf> {
    if name.len() > 2048 || name.split('/').count() > 32 {
        return Err(INVALID);
    }
    let mut dir = root.join("files");
    if !fs::symlink_metadata(&dir)?.is_dir() {
        return Err(INVALID);
    }
    let mut parts = name.split('/').peekable();
    while let Some(part) = parts.next() {
        if !valid(part) {
            return Err(INVALID);
        }
        dir.push(part);
        let last = parts.peek().is_none();
        match fs::symlink_metadata(&dir) {
            Ok(m) if !m.is_dir() && (!last || !m.is_file()) => return Err(INVALID),
            Ok(_) if last && create => return Err(CONFLICT),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound && last && create => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(MISSING),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(dir)
}
pub(crate) async fn workspace<T: Send + 'static>(
    db: &Db,
    f: impl FnOnce(&Path) -> Result<T> + Send + 'static,
) -> Result<T> {
    let root = db.root.clone();
    let guard = WORKSPACE.lock().await;
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        fs::create_dir_all(root.join("files"))?;
        if !fs::symlink_metadata(root.join("files"))?.is_dir() {
            return Err(INVALID);
        }
        f(&root)
    })
    .await
    .map_err(Error::internal)?
}
async fn record<T>(
    db: &Db,
    user: User,
    action: &'static str,
    path: String,
    result: Result<T>,
) -> Result<T> {
    let status = if result.is_ok() { "success" } else { "failed" };
    db.run(move |c| audit(c, &user.name, action, &path, status))
        .await?;
    result
}
fn read(path: &Path) -> Result<(String, String)> {
    let info = fs::symlink_metadata(path)?;
    if !info.is_file() || info.len() > MAX_TEXT as u64 {
        return Err(Error::invalid(
            "仅支持在线编辑 48 KiB 以内的 UTF-8 文本，请使用下载",
        ));
    }
    let content = fs::read_to_string(path)
        .map_err(|_| Error::invalid("无法读取为 UTF-8 文本，请下载原文件"))?;
    if content.contains('\0') {
        return Err(Error::invalid("二进制文件请使用下载"));
    }
    let rev = format!("{:x}", Sha256::digest(content.as_bytes()));
    Ok((content, rev))
}
fn modified(m: &fs::Metadata) -> Option<u64> {
    Some(
        m.modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_secs(),
    )
}
pub async fn list(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Query(q): Query<Name>,
) -> Api {
    user.admin()?;
    let result = workspace(&db, move |root| {
        let dir = if q.path.is_empty() {
            root.join("files")
        } else {
            resolve(root, &q.path, false)?
        };
        if !dir.is_dir() {
            return Err(INVALID);
        }
        let mut entries = vec![];
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let kind = entry.file_type()?;
            if !valid(&name) || !(kind.is_dir() || kind.is_file()) {
                continue;
            }
            let meta = entry.metadata()?;
            let path = if q.path.is_empty() {
                name.clone()
            } else {
                format!("{}/{}", q.path, name)
            };
            entries.push(json!({
                "path":path,"name":name,"size":meta.len(),
                "is_dir":kind.is_dir(),"modified":modified(&meta)
            }));
        }
        entries.sort_by(|a, b| {
            b["is_dir"]
                .as_bool()
                .cmp(&a["is_dir"].as_bool())
                .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
        });
        let parent = q.path.rsplit_once('/').map_or("", |p| p.0);
        Ok(json!({"files":entries,"current_path":q.path,"parent_path":parent}))
    })
    .await?;
    ok(result)
}
pub async fn content(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Query(q): Query<Name>,
) -> Api {
    user.admin()?;
    let (text, rev) = workspace(&db, move |root| read(&resolve(root, &q.path, false)?)).await?;
    ok(json!({"content":text,"revision":rev,"size":text.len(),"encoding":"utf-8"}))
}

struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
impl Temporary {
    fn create(dir: &Path) -> Result<(Self, fs::File)> {
        let tmp = dir.join(format!(".ag-{}", secret()));
        let file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        Ok((Self(tmp), file))
    }
    fn install(self, path: &Path, replace: bool) -> Result<()> {
        if replace {
            fs::rename(&self.0, path)?;
        } else {
            fs::hard_link(&self.0, path).map_err(|e| {
                if e.kind() == io::ErrorKind::AlreadyExists {
                    CONFLICT
                } else {
                    e.into()
                }
            })?;
        }
        fs::File::open(path.parent().ok_or(INVALID)?)?.sync_all()?;
        Ok(())
    }
}
pub async fn save(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Json(edit): Json<Edit>,
) -> Api {
    user.admin()?;
    if edit.content.len() > MAX_TEXT || edit.content.contains('\0') {
        return Err(Error::invalid("文本过大或包含空字符"));
    }
    let name = edit.path.clone();
    let replace = edit.revision.is_some();
    let result = workspace(&db, move |root| {
        let path = resolve(root, &edit.path, !replace)?;
        if let Some(rev) = edit.revision {
            if read(&path)?.1 != rev {
                return Err(CONFLICT);
            }
        }
        let (tmp, mut file) = Temporary::create(root)?;
        file.write_all(edit.content.as_bytes())?;
        file.sync_all()?;
        tmp.install(&path, replace)?;
        Ok(read(&path)?.1)
    })
    .await;
    let revision = record(
        &db,
        user,
        if replace { "file_save" } else { "file_create" },
        name,
        result,
    )
    .await?;
    ok(json!({"revision":revision}))
}

pub async fn upload(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Query(q): Query<Name>,
    body: Body,
) -> Api {
    user.admin()?;
    let name = q.path.clone();
    let result = async {
        let path = q.path.clone();
        // Finish consuming a bounded upload before reporting a path conflict.
        // Otherwise HTTP/1 clients can see a broken pipe instead of the 409.
        let checked = workspace(&db, move |root| resolve(root, &path, true)).await;
        let (tmp, fd) = Temporary::create(&db.root)?;
        let mut file = tokio::fs::File::from_std(fd);
        let mut chunks = body.into_data_stream();
        let mut size = 0usize;
        while let Some(chunk) = tokio::time::timeout(Duration::from_secs(30), chunks.next())
            .await
            .map_err(|_| Error(S::REQUEST_TIMEOUT, "上传超时"))?
        {
            let bytes = chunk.map_err(|_| Error::invalid("上传中断"))?;
            size += bytes.len();
            if size > MAX_UPLOAD {
                return Err(Error(S::PAYLOAD_TOO_LARGE, "单个文件不得超过 64 MiB"));
            }
            if checked.is_ok() {
                file.write_all(&bytes).await?;
            }
        }
        checked?;
        file.flush().await?;
        file.sync_all().await?;
        drop(file);
        workspace(&db, move |root| {
            tmp.install(&resolve(root, &q.path, true)?, false)
        })
        .await?;
        Ok(size)
    }
    .await;
    let size = record(&db, user, "file_upload", name, result).await?;
    ok(json!({"size":size}))
}

pub async fn download(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Query(q): Query<Name>,
) -> Result<Response> {
    user.admin()?;
    let name = q.path.clone();
    let result = workspace(&db, move |root| {
        let path = resolve(root, &q.path, false)?;
        if !path.is_file() {
            return Err(INVALID);
        }
        Ok(fs::File::open(path)?)
    })
    .await;
    let file = record(&db, user, "download_open", name, result).await?;
    let size = file.metadata()?.len();
    let body = Body::from_stream(ReaderStream::new(tokio::fs::File::from_std(file)));
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CONTENT_DISPOSITION, "attachment"),
            (header::CONTENT_LENGTH, size.to_string().as_str()),
        ],
        body,
    )
        .into_response())
}

fn mutate(root: &Path, op: Operation) -> Result<Value> {
    if op.action == "restore" {
        if op.path.len() != 64 || !op.path.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(INVALID);
        }
        let bin = root.join("trash").join(&op.path);
        let old = fs::read_to_string(bin.join("original")).map_err(|_| MISSING)?;
        let path = op.target.unwrap_or(old);
        let dest = resolve(root, &path, true)?;
        fs::rename(bin.join("item"), dest)?;
        let _ = fs::remove_file(bin.join("original"));
        let _ = fs::remove_dir(bin);
        return Ok(json!({"path":path}));
    }
    let src = resolve(root, &op.path, op.action == "mkdir")?;
    match op.action.as_str() {
        "mkdir" => fs::create_dir(src)?,
        "move" | "copy" => {
            let target = op.target.ok_or(INVALID)?;
            let dest = resolve(root, &target, true)?;
            if dest.starts_with(&src) {
                return Err(Error::invalid("不能移入自身的子目录"));
            }
            if op.action == "move" {
                fs::rename(src, dest)?;
            } else {
                if !src.is_file() {
                    return Err(Error::invalid("复制仅支持普通文件"));
                }
                let (tmp, mut file) = Temporary::create(root)?;
                io::copy(&mut fs::File::open(src)?, &mut file)?;
                file.sync_all()?;
                tmp.install(&dest, false)?;
            }
        }
        "trash" => {
            let id = secret();
            let bin = root.join("trash").join(&id);
            fs::create_dir_all(&bin)?;
            fs::write(bin.join("original"), op.path)?;
            fs::rename(src, bin.join("item"))?;
            return Ok(json!({"id":id}));
        }
        _ => return Err(Error::invalid("不支持的文件操作")),
    }
    Ok(Value::Null)
}
pub async fn operate(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Json(op): Json<Operation>,
) -> Api {
    user.admin()?;
    let action = match op.action.as_str() {
        "move" => "file_move",
        "copy" => "file_copy",
        "trash" => "file_trash",
        "restore" => "file_restore",
        "mkdir" => "folder_create",
        _ => return Err(Error::invalid("不支持的文件操作")),
    };
    let name = match &op.target {
        Some(to) => format!("{} → {to}", op.path),
        None => op.path.clone(),
    };
    let result = workspace(&db, move |root| mutate(root, op)).await;
    ok(record(&db, user, action, name, result).await?)
}
pub async fn trash(State(db): State<Db>, Extension(user): Extension<User>) -> Api {
    user.admin()?;
    let entries=workspace(&db,|root|{
        let dir=root.join("trash");
        fs::create_dir_all(&dir)?;
        let mut list=vec![];
        for item in fs::read_dir(dir)?{
            let item=item?;
            let bin=item.path();
            if !bin.join("item").try_exists()?{continue;}
            list.push(json!({"id":item.file_name().to_string_lossy(),"path":fs::read_to_string(bin.join("original"))?,
                "modified":modified(&item.metadata()?)}));
        }
        list.sort_by_key(|e|std::cmp::Reverse(e["modified"].as_u64()));
        Ok(list)
    }).await?;
    ok(json!({"list":entries}))
}

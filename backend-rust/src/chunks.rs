//! Sequential uploads stay outside the workspace until the final hard link.
use super::*;
const PART: usize = 4 * 1024 * 1024;
// Keep concurrent requests bounded even if multiple tabs upload at once.
static IN_FLIGHT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
const MAX: u64 = 1024 * 1024 * 1024;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    action: String,
    path: String,
    total: u64,
    id: Option<String>,
    offset: Option<u64>,
}
pub async fn chunk(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Query(q): Query<Part>,
    body: Body,
) -> Api {
    user.admin()?;
    if q.total == 0 || q.total > MAX || q.path.len() > 2048 {
        return Err(Error::invalid("文件上限为 1 GiB"));
    }
    let start = q.action == "start";
    let id = match (&q.id, start) {
        (None, true) => secret(),
        (Some(id), false) if crate::vault::valid_id(id) => id.clone(),
        _ => return Err(INVALID),
    };
    let _slot = IN_FLIGHT
        .try_acquire()
        .map_err(|_| Error(S::TOO_MANY_REQUESTS, "传输繁忙，请稍后继续"))?;
    let mut bytes = Vec::new();
    if q.action == "part" {
        let mut stream = body.into_data_stream();
        while let Some(data) = tokio::time::timeout(Duration::from_secs(30), stream.next())
            .await
            .map_err(|_| Error(S::REQUEST_TIMEOUT, "上传超时"))?
        {
            let data = data.map_err(|_| Error::invalid("分片传输失败"))?;
            if bytes.len() + data.len() > PART {
                return Err(Error(S::PAYLOAD_TOO_LARGE, "每片最多 4 MiB"));
            }
            bytes.extend_from_slice(&data);
        }
        if bytes.is_empty() {
            return Err(INVALID);
        }
    }
    let label = q.path.clone();
    let finish = q.action == "finish";
    let key = format!(
        "{:x}",
        Sha256::digest(format!("{}:{}:{}:{}", user.id, id, q.total, q.path))
    );
    if q.action == "status" {
        let input = workspace(&db, move |root| {
            let path = root.join("transfers").join(key);
            if !fs::symlink_metadata(&path).map_err(|_| MISSING)?.is_file() {
                return Err(INVALID);
            }
            Ok(fs::File::open(path)?)
        })
        .await?;
        return ok(
            tokio::task::spawn_blocking(move || fingerprints(input, q.total))
                .await
                .map_err(Error::internal)??,
        );
    }
    let result = workspace(&db, move |root| {
        let dir = root.join("transfers");
        fs::create_dir_all(&dir)?;
        let file = dir.join(key);
        if start {
            resolve(root, &q.path, true)?;
            let mut active = 0;
            for entry in fs::read_dir(&dir)? {
                let e = entry?;
                if !e.file_type()?.is_file() {
                    continue;
                }
                if e.metadata()?
                    .modified()?
                    .elapsed()
                    .is_ok_and(|d| d.as_secs() > 86400)
                {
                    fs::remove_file(e.path())?
                } else {
                    active += 1
                }
            }
            if active >= 8 {
                return Err(Error::invalid(
                    "并行上传已达上限，未完成分片将在 24 小时后于下次上传清理",
                ));
            }
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(file)?;
            return Ok(json!({"id":id}));
        }
        let meta = fs::symlink_metadata(&file).map_err(|_| MISSING)?;
        if !meta.is_file() {
            return Err(INVALID);
        }
        match q.action.as_str() {
            "cancel" => fs::remove_file(file)?,
            "part" => {
                let end = meta.len() + bytes.len() as u64;
                if q.offset != Some(meta.len()) || end > q.total {
                    return Err(CONFLICT);
                }
                let mut output = fs::OpenOptions::new().append(true).open(file)?;
                if let Err(e) = output.write_all(&bytes) {
                    output.set_len(meta.len())?;
                    return Err(e.into());
                }
                return Ok(json!({"offset":end}));
            }
            "finish" => {
                if meta.len() != q.total {
                    return Err(Error::invalid("文件尚未传输完整"));
                }
                let dest = resolve(root, &q.path, true)?;
                fs::File::open(&file)?.sync_all()?;
                Temporary(file).install(&dest, false)?;
            }
            _ => return Err(INVALID),
        }
        Ok(json!({"size":meta.len()}))
    })
    .await;
    if finish {
        ok(record(&db, user, "file_upload", label, result).await?)
    } else {
        ok(result?)
    }
}

// Hash a bounded snapshot outside the workspace lock. The next append still checks
// the offset under the lock in case a different browser advanced this transfer.
fn fingerprints(mut input: fs::File, total: u64) -> Result<Value> {
    use std::io::Read;
    let offset = input.metadata()?.len();
    if offset > total {
        return Err(CONFLICT);
    }
    let mut remaining = offset;
    let mut hashes = Vec::new();
    let mut buf = vec![0u8; 65536];
    while remaining > 0 {
        let mut n = remaining.min(PART as u64);
        remaining -= n;
        let mut hash = Sha256::new();
        while n > 0 {
            let size = n.min(buf.len() as u64) as usize;
            input.read_exact(&mut buf[..size])?;
            hash.update(&buf[..size]);
            n -= size as u64;
        }
        hashes.push(format!("{:x}", hash.finalize()));
    }
    Ok(json!({"offset":offset,"hashes":hashes}))
}

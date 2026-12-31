//! Chunk transfer, resume checks and final publication under the directory lock.
use super::*;

fn replace_meta(dst: &Path) -> Result<Metadata> {
    let m = regular(dst)?.metadata().map_err(io_error)?;
    if m.nlink() != 1 || m.mode() & 0o6000 != 0 {
        return Err(BLOCKED);
    }
    Ok(m)
}
// Each socket carries exactly one request. The web process never receives a
// privileged descriptor. Range validation and commit happen in this service.
pub(crate) fn transfer(input: impl Read) -> Result<(Value, Vec<u8>)> {
    use crate::protocol::{Transfer, HEADER_MAX, PART_SIZE};
    use rustix::fs::{flock, FlockOperation};
    const MAX_FILE: u64 = 8 * 1024 * 1024 * 1024;
    let mut buf = Vec::new();
    input
        .take((HEADER_MAX + PART_SIZE + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(io_error)?;
    let n = buf
        .iter()
        .take(HEADER_MAX)
        .position(|c| *c == b'\n')
        .ok_or(INVALID)?;
    let q: Transfer = serde_json::from_slice(&buf[..n]).map_err(|_| INVALID)?;
    let payload = &buf[n + 1..];
    if q.offset > q.size || payload.len() > PART_SIZE || (!payload.is_empty() && q.action != "part")
    {
        return Err(INVALID);
    }
    let dir = Dir::open(&q.path)?;
    let dst = dir.path().join(component(&q.name)?);
    if q.action == "read" {
        let mut f = regular(&dst)?;
        let m = f.metadata().map_err(io_error)?;
        let rev = version(&m);
        if q.size != m.len() || q.offset != 0 && q.id.as_deref() != Some(rev.as_str()) {
            return Err(STALE);
        }
        let len = (q.size - q.offset).min(PART_SIZE as u64) as usize;
        let mut raw = vec![0; len];
        f.seek(SeekFrom::Start(q.offset)).map_err(io_error)?;
        f.read_exact(&mut raw).map_err(io_error)?;
        if version(&f.metadata().map_err(io_error)?) != rev {
            return Err(STALE);
        }
        return Ok((json!({"id":rev,"length":len}), raw));
    }
    if q.size > MAX_FILE {
        return Err((413, "宿主机上传单个文件上限为 8 GiB"));
    }
    if q.action == "inspect" {
        let m = replace_meta(&dst)?;
        return Ok((
            json!({"id":version(&m),"size":m.len(),"modified":m.mtime()}),
            vec![],
        ));
    }
    let start = q.action == "start";
    // Bind a replacement to the original inode/version and every resumed chunk.
    let id = if start {
        let key = revision()?;
        if let Some(expected) = q.id {
            if version(&replace_meta(&dst)?) != expected {
                return Err(STALE);
            }
            format!("{key}:{expected}")
        } else {
            if fs::symlink_metadata(&dst).is_ok() {
                return Err(STALE);
            }
            key
        }
    } else {
        q.id.ok_or(INVALID)?
    };
    let (nonce, expected) = id
        .split_once(':')
        .map_or((id.as_str(), None), |(key, rev)| (key, Some(rev)));
    if !valid_id(nonce) || id.len() > 240 {
        return Err(INVALID);
    }
    let key = format!(
        "{:x}",
        Sha256::digest(format!("{id}:{}:{}", q.size, q.name))
    );
    let tmp = dir.path().join(format!(".ag-upload-{key}"));
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(start)
        .mode(0o600)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(&tmp)
        .map_err(io_error)?;
    flock(&file, FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| (409, "文件正在传输，请稍后重试"))?;
    let m = file.metadata().map_err(io_error)?;
    if !m.is_file() || m.uid() != 0 || m.mode() & 0o077 != 0 || m.nlink() != 1 || m.len() > q.size {
        return Err(STALE);
    }
    let offset = m.len();
    let reply = match q.action.as_str() {
        "start" => json!({"id":id,"offset":0}),
        "status" => {
            // At most 64 chunks per call; avoid holding a worker for a whole multi-GiB file.
            if q.offset > offset || q.offset % PART_SIZE as u64 != 0 {
                return Err(INVALID);
            }
            file.seek(SeekFrom::Start(q.offset)).map_err(io_error)?;
            let mut remaining = offset - q.offset;
            let mut hashes = vec![];
            let mut chunk = vec![0; PART_SIZE];
            while remaining > 0 && hashes.len() < 64 {
                let used = remaining.min(PART_SIZE as u64) as usize;
                file.read_exact(&mut chunk[..used]).map_err(io_error)?;
                hashes.push(format!("{:x}", Sha256::digest(&chunk[..used])));
                remaining -= used as u64;
            }
            json!({"offset":offset,"hashes":hashes})
        }
        "part" => {
            if offset != q.offset || payload.is_empty() || payload.len() as u64 > q.size - offset {
                return Err(STALE);
            }
            file.seek(SeekFrom::Start(offset)).map_err(io_error)?;
            if let Err(e) = file.write_all(payload) {
                let _ = file.set_len(offset);
                return Err(io_error(e));
            }
            file.sync_data().map_err(io_error)?;
            json!({"offset":offset+payload.len() as u64})
        }
        "cancel" | "finish" => {
            let current = fs::symlink_metadata(&tmp).map_err(io_error)?;
            if current.dev() != m.dev() || current.ino() != m.ino() {
                return Err(STALE);
            }
            if q.action == "finish" {
                if offset != q.size {
                    return Err(STALE);
                }
                let guard = File::open("/").map_err(io_error)?;
                flock(&guard, FlockOperation::NonBlockingLockExclusive).map_err(|_| STALE)?;
                file.sync_all().map_err(io_error)?;
                if let Some(v) = expected {
                    let old = replace_meta(&dst)?;
                    if version(&old) != v {
                        return Err((409, "上传期间目标已修改，请取消上传后重新选择文件"));
                    }
                    std::os::unix::fs::fchown(&file, Some(old.uid()), Some(old.gid()))
                        .map_err(io_error)?;
                    file.set_permissions(fs::Permissions::from_mode(old.mode() & 0o777))
                        .map_err(io_error)?;
                    if let Err(e) = fs::rename(&tmp, &dst) {
                        let _ = fs::remove_file(&tmp);
                        return Err(io_error(e));
                    }
                } else {
                    dir.publish(&file, &tmp, &dst)?;
                }
            } else {
                fs::remove_file(tmp).map_err(io_error)?
            }
            dir.0.sync_all().map_err(io_error)?;
            json!({"offset":offset})
        }
        _ => return Err(INVALID),
    };
    Ok((reply, Vec::new()))
}

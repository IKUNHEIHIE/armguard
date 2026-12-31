//! Administrator file operations. Never pass a path or user text to a shell.
use super::{rename, valid_id, BIN, BLOCKED, STALE};
use crate::{protocol::Admin, revision, Failure, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use rustix::fs::{openat2, Mode, OFlags, ResolveFlags, CWD};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        io::AsRawFd,
    },
    path::{Path, PathBuf},
};

#[path = "file_tree.rs"]
pub(crate) mod tree;
const INVALID: Failure = (400, "请检查路径或文件名");
const MAX: usize = 1024 * 1024;
const TEXT: Failure = (400, "仅支持 1 MiB 以内的 UTF-8 文本，其他文件请下载");
const PAGE: usize = 500;
fn io_error(e: io::Error) -> Failure {
    match e.kind() {
        io::ErrorKind::NotFound => (404, "找不到文件或目录，请刷新"),
        io::ErrorKind::AlreadyExists => STALE,
        io::ErrorKind::PermissionDenied => BLOCKED,
        io::ErrorKind::ReadOnlyFilesystem => (403, "所在文件系统为只读"),
        io::ErrorKind::StorageFull => (409, "磁盘空间不足"),
        _ => (409, "文件操作失败，请检查文件类型和挂载状态"),
    }
}
fn component(s: &str) -> Result<&str> {
    if matches!(s, "" | "." | ".." | BIN)
        || s.len() > 255
        || s.contains('/')
        || s.chars().any(char::is_control)
    {
        return Err(INVALID);
    }
    Ok(s)
}
// Anchor operations to a live directory descriptor even if an ancestor is renamed.
// Links are resolved explicitly in the listing, never followed in a write.
pub(super) struct Dir(File);
impl Dir {
    pub(super) fn open(path: &str) -> Result<Self> {
        let mut abs = PathBuf::from("/");
        for s in path.split('/').filter(|s| !s.is_empty()) {
            abs.push(component(s)?);
        }
        if ["/proc", "/dev", "/sys"].iter().any(|s| abs.starts_with(s)) {
            return Err((403, "内核与设备目录不支持普通文件操作"));
        }
        let fd = openat2(
            CWD,
            &abs,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS,
        )
        .map_err(|e| {
            if e == rustix::io::Errno::LOOP {
                (400, "请通过列表打开链接指向的实际目录")
            } else {
                io_error(e.into())
            }
        })?;
        Ok(Self(fd.into()))
    }
    pub(super) fn path(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.0.as_raw_fd()))
    }
    // Only newly published static assets in the public web tree need to be
    // readable by Nginx. Keep dotfiles, partial uploads and other paths private.
    fn public_dir(&self) -> bool {
        fs::read_link(self.path()).ok().is_some_and(|p| {
            p.strip_prefix("/www/wwwroot").is_ok_and(|rel| {
                !rel.as_os_str().is_empty()
                    && rel.iter().all(|s| !s.as_encoded_bytes().starts_with(b"."))
            })
        })
    }
    fn php_dir(&self) -> bool {
        let Some(p) = fs::read_link(self.path()).ok() else {
            return false;
        };
        let Ok(rel) = p.strip_prefix("/var/lib/docker/volumes") else {
            return false;
        };
        let mut parts = rel.iter();
        let Some(project) = parts
            .next()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_suffix("_data"))
            .filter(|s| s.starts_with("ags-"))
        else {
            return false;
        };
        if parts.next().and_then(|s| s.to_str()) != Some("_data")
            || parts.any(|s| s.as_encoded_bytes().starts_with(b"."))
        {
            return false;
        }
        let Ok(file) = regular(&PathBuf::from(format!(
            "/var/lib/armguard-ops/{project}.json"
        ))) else {
            return false;
        };
        serde_json::from_reader::<_, Value>(file.take(65536)).is_ok_and(|doc| {
            doc["x-armguard"]["kind"] == "php" && doc["x-armguard"]["name"] == &project[4..]
        })
    }
    fn public_child(&self, name: &str) -> bool {
        !name.starts_with('.')
            && (self.public_dir()
                || self.php_dir()
                || fs::read_link(self.path()).is_ok_and(|p| p == Path::new("/www/wwwroot")))
    }
    fn publish(&self, file: &File, tmp: &Path, dst: &Path) -> Result<()> {
        let public = dst.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
            (crate::static_site::allowed(n) && self.public_dir())
                || (!n.starts_with('.')
                    && (crate::static_site::allowed(n) || n.ends_with(".php"))
                    && self.php_dir())
        });
        if public {
            file.set_permissions(fs::Permissions::from_mode(0o644))
                .map_err(io_error)?;
        }
        if let Err(err) = rename(tmp, dst) {
            if public {
                file.set_permissions(fs::Permissions::from_mode(0o600))
                    .map_err(io_error)?;
            }
            return Err(err);
        }
        Ok(())
    }
    fn bin(&self, create: bool) -> Result<Option<Self>> {
        let trash = self.path().join(BIN);
        if create {
            if let Err(e) = fs::create_dir(&trash) {
                if e.kind() != io::ErrorKind::AlreadyExists {
                    return Err(io_error(e));
                }
            }
        }
        let fd = match rustix::fs::openat(
            &self.0,
            BIN,
            OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY,
            Mode::empty(),
        ) {
            Ok(fd) => File::from(fd),
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(_) => return Err(BLOCKED),
        };
        let m = fd.metadata().map_err(io_error)?;
        if m.uid() != 0 || m.mode() & 0o077 != 0 {
            return Err(BLOCKED);
        }
        Ok(Some(Self(fd)))
    }
}
// Existing callers send just the offset. The file manager requests smaller pages.
fn page_range(target: &str) -> Result<(usize, usize)> {
    if target.is_empty() {
        return Ok((0, PAGE));
    }
    let (offset, limit) = match target.split_once(':') {
        Some((offset, size)) => (offset, size.parse::<usize>().map_err(|_| INVALID)?),
        None => (target, PAGE),
    };
    if !(1..=PAGE).contains(&limit) {
        return Err(INVALID);
    }
    Ok((offset.parse().map_err(|_| INVALID)?, limit))
}

fn list(dir: &Dir, bin: bool, range: (usize, usize), query: &str) -> Result<Value> {
    let (offset, limit) = range;
    let mut entries = Vec::new();
    let query = query.trim().to_lowercase();
    let mut iter = fs::read_dir(dir.path())
        .map_err(io_error)?
        .filter_map(|entry| {
            let e = entry.ok()?;
            let key = e.file_name().into_string().ok()?;
            let name = if bin {
                let (id, name) = key.split_once('_')?;
                if !valid_id(id) {
                    return None;
                }
                name
            } else {
                if key.starts_with(".ag-") {
                    return None;
                }
                key.as_str()
            };
            component(name).ok()?;
            if !query.is_empty() && !name.to_lowercase().contains(&query) {
                return None;
            }
            Some((e, key))
        })
        .skip(offset);
    for (e, key) in iter.by_ref().take(limit) {
        let (id, name) = if bin {
            key.split_once('_').ok_or(INVALID)?
        } else {
            ("", key.as_str())
        };
        let Ok(m) = fs::symlink_metadata(e.path()) else {
            continue;
        };
        let kind = if m.is_symlink() {
            "link"
        } else if m.is_dir() {
            "dir"
        } else if m.is_file() {
            "file"
        } else {
            "special"
        };
        let link = if m.is_symlink() {
            fs::canonicalize(e.path()).ok()
        } else {
            None
        };
        entries.push(json!({"id":id,"name":name,"dir":m.is_dir(),"kind":kind,"link":link,"linkDir":m.is_symlink() && e.path().is_dir(),
           "uid":m.uid(),"gid":m.gid(),"size":m.len(),"mode":format!("{:04o}",m.mode()&0o7777),"modified":m.mtime()}));
    }
    Ok(json!({"root":"/","entries":entries,"truncated":iter.next().is_some()}))
}
fn regular(path: &Path) -> Result<File> {
    if !fs::symlink_metadata(path).map_err(io_error)?.is_file() {
        return Err(BLOCKED);
    }
    let f = OpenOptions::new()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)
        .map_err(io_error)?;
    if !f.metadata().map_err(io_error)?.is_file() {
        return Err(BLOCKED);
    }
    Ok(f)
}
fn text(path: &Path) -> Result<(String, String, Metadata)> {
    let f = regular(path)?;
    let m = f.metadata().map_err(io_error)?;
    let mut s = String::new();
    f.take(MAX as u64 + 1)
        .read_to_string(&mut s)
        .map_err(|_| TEXT)?;
    if s.len() > MAX || s.contains('\0') {
        return Err(TEXT);
    }
    let hash = format!("{:x}", Sha256::digest(s.as_bytes()));
    Ok((s, hash, m))
}
fn staged(
    dir: &Dir,
    dst: &Path,
    replace: Option<&str>,
    write: impl FnOnce(&mut File) -> Result<()>,
) -> Result<()> {
    let temp = dir.path().join(format!(".ag-{}", revision()?));
    let mut out = OpenOptions::new()
        .read(true)
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&temp)
        .map_err(io_error)?;
    let result = (|| {
        write(&mut out)?;
        if let Some(rev) = replace {
            let (_, old, meta) = text(dst)?;
            if old != rev {
                return Err(STALE);
            }
            if meta.nlink() != 1 || meta.mode() & 0o6000 != 0 {
                return Err((409, "特殊权限或硬链接文件请另存为新文件"));
            }
            std::os::unix::fs::fchown(&out, Some(meta.uid()), Some(meta.gid()))
                .map_err(io_error)?;
            out.set_permissions(fs::Permissions::from_mode(meta.mode() & 0o777))
                .map_err(io_error)?;
        }
        out.sync_all().map_err(io_error)?;
        if replace.is_some() {
            fs::rename(&temp, dst).map_err(io_error)
        } else {
            dir.publish(&out, &temp, dst)
        }
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}
fn movable(p: &Path) -> Result<()> {
    let m = fs::symlink_metadata(p).map_err(io_error)?;
    if m.is_dir() || m.is_file() || m.is_symlink() {
        Ok(())
    } else {
        Err(BLOCKED)
    }
}
fn copy_to(src: &Path, dir: &Dir, dst: &Path) -> Result<()> {
    let f = regular(src)?;
    let size = f.metadata().map_err(io_error)?.len();
    if size > 1024 * 1024 * 1024 {
        return Err((400, "单次复制上限为 1 GiB"));
    }
    staged(dir, dst, None, |out| {
        if io::copy(&mut f.take(size), out).map_err(io_error)? != size {
            return Err(STALE);
        }
        Ok(())
    })
}

// Binary transfers use the same authenticated read/save protocol. A partial upload
// stays private and the final rename never replaces an existing file.
fn binary(r: &Admin, dir: &Dir, path: &Path) -> Result<Value> {
    if r.op == "read" {
        let offset = r.target.parse::<u64>().map_err(|_| INVALID)?;
        let mut f = regular(path)?;
        let m = f.metadata().map_err(io_error)?;
        let rev = version(&m);
        if offset > m.len() || r.revision.as_ref().is_some_and(|v| v != &rev) {
            return Err(STALE);
        }
        f.seek(SeekFrom::Start(offset)).map_err(io_error)?;
        let mut bytes = Vec::new();
        (&mut f).take(1024 * 1024)
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        if version(&f.metadata().map_err(io_error)?) != rev {
            return Err(STALE);
        }
        return Ok(json!({"content":STANDARD.encode(bytes),"size":m.len(),"revision":rev}));
    }
    if r.op != "save" {
        return Err(INVALID);
    }
    let (offset, total) = r.target.split_once('/').ok_or(INVALID)?;
    let offset = offset.parse::<u64>().map_err(|_| INVALID)?;
    let total = total.parse::<u64>().map_err(|_| INVALID)?;
    let bytes = STANDARD
        .decode(r.content.as_deref().ok_or(INVALID)?)
        .map_err(|_| INVALID)?;
    let end = offset.checked_add(bytes.len() as u64).ok_or(INVALID)?;
    if end > total || total > 1024 * 1024 * 1024 || (bytes.is_empty() && total != 0) {
        return Err(INVALID);
    }
    let id = match r.revision.as_deref() {
        Some(id) if valid_id(id) && offset > 0 => id.to_owned(),
        None if offset == 0 => revision()?,
        _ => return Err(INVALID),
    };
    if fs::symlink_metadata(path).is_ok() {
        return Err(STALE);
    }
    let tmp = dir.path().join(format!(".ag-upload-{id}"));
    let mut out = OpenOptions::new()
        .append(true)
        .create_new(offset == 0)
        .mode(0o600)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(&tmp)
        .map_err(io_error)?;
    let m = out.metadata().map_err(io_error)?;
    if !m.is_file() || m.nlink() != 1 || m.uid() != 0 || m.mode() & 0o077 != 0 || m.len() != offset
    {
        return Err(STALE);
    }
    out.write_all(&bytes).map_err(io_error)?;
    if end == total {
        out.sync_all().map_err(io_error)?;
        dir.publish(&out, &tmp, path)?;
    }
    Ok(json!({"revision":id,"offset":end}))
}
#[path = "remote_download.rs"]
mod remote_download;
pub(super) fn handle(r: Admin) -> Result<Value> {
    let dir = Dir::open(&r.path)?;
    if r.op == "remote_download" && r.scope == "system" {
        let dst = dir.path().join(component(&r.name)?);
        if dst.try_exists().map_err(io_error)? {
            return Err((409, "同名文件已存在，请更改保存名称"));
        }
        let url = r.content.as_deref().ok_or(INVALID)?;
        staged(&dir, &dst, None, |file| remote_download::fetch(url, file))?;
        return Ok(json!({}));
    }
    let guard = File::open("/").map_err(io_error)?;
    if !matches!(r.op.as_str(), "list" | "recycle" | "read") {
        rustix::fs::flock(&guard, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .map_err(|_| (409, "文件操作正忙，请重试"))?;
    }
    if matches!(r.op.as_str(), "list" | "recycle") {
        let range = page_range(&r.target)?;
        if r.op == "list" {
            return list(&dir, false, range, &r.name);
        }
        return match dir.bin(false)? {
            Some(d) => list(&d, true, range, &r.name),
            None => Ok(json!({"root":"/","entries":[],"truncated":false})),
        };
    }
    let name = component(&r.name)?;
    let path = dir.path().join(name);
    if r.scope == "binary" {
        return binary(&r, &dir, &path);
    }
    if r.path.trim_matches('/').is_empty()
        && matches!(
            name,
            "etc"
                | "usr"
                | "root"
                | "boot"
                | "sys"
                | "dev"
                | "proc"
                | "run"
                | "var"
                | "lib"
                | "lib64"
                | "sbin"
                | "bin"
                | "tmp"
                | "srv"
                | "home"
                | "opt"
        )
        && matches!(r.op.as_str(), "move" | "rename" | "trash")
    {
        return Err((403, "不能整体移动系统顶层目录"));
    }
    match r.op.as_str() {
        "chmod" => {
            let mode = u32::from_str_radix(&r.target, 8).map_err(|_| INVALID)?;
            if r.target.len() != 3
                || mode > 0o777
                || !r.target.bytes().all(|b| matches!(b, b'0'..=b'7'))
            {
                return Err(INVALID);
            }
            let f = if fs::symlink_metadata(&path).map_err(io_error)?.is_dir() {
                File::from(
                    rustix::fs::openat(
                        &dir.0,
                        name,
                        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                        Mode::empty(),
                    )
                    .map_err(|_| BLOCKED)?,
                )
            } else {
                regular(&path)?
            };
            let m = f.metadata().map_err(io_error)?;
            if !m.is_dir() && (m.nlink() != 1 || m.mode() & 0o6000 != 0) {
                return Err((403, "不修改多重硬链接或特权文件的权限"));
            }
            if r.revision.as_deref() != Some(&format!("{:04o}", m.mode() & 0o7777)) {
                return Err((409, "权限已变化，请刷新目录"));
            }
            f.set_permissions(fs::Permissions::from_mode((m.mode() & 0o7000) | mode))
                .map_err(io_error)?;
            return Ok(
                json!({"mode":format!("{:04o}",f.metadata().map_err(io_error)?.mode()&0o7777)}),
            );
        }
        "read" => {
            let (content, revision, _) = text(&path)?;
            return Ok(json!({"content":content,"revision":revision}));
        }
        "save" => {
            let value = r.content.as_deref().ok_or(TEXT)?;
            if value.len() > MAX || value.contains('\0') {
                return Err(TEXT);
            }
            staged(&dir, &path, r.revision.as_deref(), |out| {
                out.write_all(value.as_bytes()).map_err(io_error)
            })?;
            dir.0.sync_all().map_err(io_error)?;
            return Ok(json!({"revision":format!("{:x}",Sha256::digest(value.as_bytes()))}));
        }
        "mkdir" => {
            fs::create_dir(&path).map_err(io_error)?;
            if dir.public_child(name) {
                let child = File::from(
                    rustix::fs::openat(
                        &dir.0,
                        name,
                        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                        Mode::empty(),
                    )
                    .map_err(|_| BLOCKED)?,
                );
                child
                    .set_permissions(fs::Permissions::from_mode(0o755))
                    .map_err(io_error)?;
            }
        }
        "zip" => {
            let names: Vec<String> =
                serde_json::from_str(r.content.as_deref().ok_or(INVALID)?).map_err(|_| INVALID)?;
            if names.is_empty() || names.len() > 100 || !name.to_ascii_lowercase().ends_with(".zip")
            {
                return Err(INVALID);
            }
            staged(&dir, &path, None, |out| {
                tree::pack_selection(&dir, &names, out)
            })?;
        }
        "extract" => {
            let dest = component(&r.target)?;
            tree::unpack(&dir, dest, regular(&path)?, false)?;
        }
        "rename" => {
            movable(&path)?;
            rename(&path, &dir.path().join(component(&r.target)?))?
        }
        "move" | "copy" => {
            let (parent, leaf) = r.target.rsplit_once('/').ok_or(INVALID)?;
            if !r.target.starts_with('/') {
                return Err(INVALID);
            }
            let dest = Dir::open(parent)?;
            let dst = dest.path().join(component(leaf)?);
            if r.op == "copy" {
                if fs::symlink_metadata(&path).map_err(io_error)?.is_dir() {
                    tree::copy_folder(&dir, name, &dest, leaf)?
                } else {
                    copy_to(&path, &dest, &dst)?
                }
            } else {
                movable(&path)?;
                rename(&path, &dst)?
            }
            dest.0.sync_all().map_err(io_error)?;
        }
        "trash" => {
            movable(&path)?;
            let bin = dir.bin(true)?.ok_or(STALE)?;
            rename(&path, &bin.path().join(format!("{}_{}", revision()?, name)))?;
            bin.0.sync_all().map_err(io_error)?;
        }
        "recover" => {
            let id = r
                .revision
                .as_deref()
                .filter(|id| valid_id(id))
                .ok_or(INVALID)?;
            let bin = dir.bin(false)?.ok_or(STALE)?;
            let src = bin.path().join(format!("{id}_{name}"));
            movable(&src)?;
            rename(&src, &dir.path().join(component(&r.target)?))?;
            bin.0.sync_all().map_err(io_error)?;
        }
        _ => return Err(INVALID),
    }
    dir.0.sync_all().map_err(io_error)?;
    Ok(json!({}))
}

fn version(m: &Metadata) -> String {
    format!(
        "{}-{}-{}-{}-{}-{}-{}",
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec()
    )
}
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pages_skip_hidden_and_invalid_entries_before_counting() {
        assert_eq!(page_range("500"), Ok((500, PAGE)));
        assert_eq!(page_range(""), Ok((0, PAGE)));
        for invalid in ["0:0", "0:501", "-1:100", "100:"] {
            assert!(page_range(invalid).is_err());
        }
        let path = std::env::temp_dir().join(revision().unwrap());
        fs::create_dir(&path).unwrap();
        let dir = Dir::open(path.to_str().unwrap()).unwrap();
        for i in 0..201 {
            fs::write(path.join(format!("Item-{i}")), []).unwrap();
        }
        for name in [".ag-item", "item\n", "other"] {
            fs::write(path.join(name), []).unwrap();
        }
        let mut seen = std::collections::HashSet::new();
        for (offset, count) in [(0, 100), (100, 100), (200, 1)] {
            let range = page_range(&format!("{offset}:100")).unwrap();
            let page = list(&dir, false, range, "item").unwrap();
            assert_eq!(page["truncated"], offset < 200);
            let entries = page["entries"].as_array().unwrap();
            assert_eq!(entries.len(), count);
            for entry in entries {
                assert!(seen.insert(entry["name"].as_str().unwrap().to_owned()));
            }
        }
        fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn download_revision_is_stable_until_file_changes() {
        let path = std::env::temp_dir().join(revision().unwrap());
        fs::create_dir(&path).unwrap();
        let file = path.join("sample");
        fs::write(&file, b"sample").unwrap();
        let read = |offset: u64, id: &Value| {
            let header = json!({"action":"read","path":path,"name":"sample","size":6,"offset":offset,"id":id});
            transfer(format!("{header}\n").as_bytes())
        };
        let (meta, bytes) = read(0, &Value::Null).unwrap();
        assert_eq!(bytes, b"sample");
        assert_eq!(read(3, &meta["id"]).unwrap().1, b"ple");
        fs::rename(&file, path.join("old")).unwrap();
        fs::write(&file, b"edited").unwrap();
        assert_eq!(read(3, &meta["id"]), Err(STALE));
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn hidden_names_and_system_boundaries() {
        assert_eq!(component(".env"), Ok(".env"));
        for invalid in ["", ".", "..", "a/b", "x\n", BIN] {
            assert!(component(invalid).is_err());
        }
        for invalid in ["/proc/self", "//sys", "/dev/", "/var/../etc"] {
            assert!(Dir::open(invalid).is_err());
        }
    }

    #[test]
    fn editing_keeps_mode_and_rejects_stale_content() {
        let path = std::env::temp_dir().join(revision().unwrap());
        fs::create_dir(&path).unwrap();
        let dir = Dir::open(path.to_str().unwrap()).unwrap();
        let file = path.join(".dotfile");
        fs::write(&file, b"before").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        let (_, rev, _) = text(&file).unwrap();
        let save = || {
            staged(&dir, &file, Some(&rev), |out| {
                out.write_all(b"after").map_err(io_error)
            })
        };
        save().unwrap();
        assert_eq!(save(), Err(STALE));
        let (content, _, meta) = text(&file).unwrap();
        assert_eq!(content, "after");
        assert_eq!(meta.mode() & 0o777, 0o640);
        let link = path.join("link");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(regular(&link).is_err());
        fs::remove_file(link).unwrap();
        fs::remove_file(file).unwrap();
        fs::remove_dir(path).unwrap();
    }
}

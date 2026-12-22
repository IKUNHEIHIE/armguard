//! Bounded, descriptor-anchored tree operations shared by files and website backups.
use super::*;
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};
const LARGE: Failure = (413, "目录最多 10000 项、32 层、1 GiB，请分批处理");
const BAD: Failure = (400, "请检查 ZIP、文件名或目录中的链接和特殊文件");
const LIMIT: u64 = 1024 * 1024 * 1024;
pub(crate) const ZIP_LIMIT: u64 = LIMIT + 32 * 1024 * 1024;
fn child(parent: &Dir, name: &str) -> Result<Dir> {
    let fd = rustix::fs::openat(
        &parent.0,
        component(name)?,
        OFlags::DIRECTORY | OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| BAD)?;
    Ok(Dir(fd.into()))
}
fn names(dir: &Dir) -> Result<Vec<String>> {
    let mut result = Vec::new();
    for ent in fs::read_dir(dir.path()).map_err(io_error)? {
        let name = ent
            .map_err(io_error)?
            .file_name()
            .into_string()
            .map_err(|_| BAD)?;
        if name == BIN || name.starts_with(".ag-") {
            continue;
        }
        if result.len() >= 10000 {
            return Err(LARGE);
        }
        result.push(name);
    }
    Ok(result)
}
struct Budget {
    left: u64,
    items: usize,
}
impl Budget {
    fn charge(&mut self, key: &str, size: u64) -> Result<()> {
        self.items += 1;
        if self.items > 10000 || key.len() > 2048 || key.split('/').count() > 32 {
            return Err(LARGE);
        }
        self.left = self.left.checked_sub(size).ok_or(LARGE)?;
        Ok(())
    }
}
fn walk(
    parent: &Dir,
    items: &[String],
    prefix: &str,
    budget: &mut Budget,
    visit: &mut impl FnMut(&str, Option<(File, u64)>) -> Result<()>,
) -> Result<()> {
    for name in items {
        let path = parent.path().join(component(name)?);
        let key = format!("{prefix}{name}");
        if key.contains('\\') || key.contains(':') || name.starts_with(".ag-") {
            return Err(BAD);
        }
        let m = fs::symlink_metadata(&path).map_err(io_error)?;
        if m.is_dir() {
            budget.charge(&key, 0)?;
            let sub = child(parent, name)?;
            visit(&key, None)?;
            walk(&sub, &names(&sub)?, &format!("{key}/"), budget, visit)?;
        } else {
            let f = regular(&path)?;
            let size = f.metadata().map_err(io_error)?.len();
            budget.charge(&key, size)?;
            visit(&key, Some((f, size)))?;
        }
    }
    Ok(())
}
pub(super) fn pack_selection(dir: &Dir, items: &[String], out: &mut File) -> Result<()> {
    let mut zip = ZipWriter::new(out);
    let opt = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(1));
    walk(
        dir,
        items,
        "",
        &mut Budget {
            left: LIMIT,
            items: 0,
        },
        &mut |key, src| {
            if let Some((f, len)) = src {
                zip.start_file(key, opt).map_err(|_| BAD)?;
                if io::copy(&mut f.take(len), &mut zip).map_err(io_error)? != len {
                    return Err(STALE);
                }
            } else {
                zip.add_directory(format!("{key}/"), opt).map_err(|_| BAD)?
            }
            Ok(())
        },
    )?;
    let file = zip.finish().map_err(|_| BAD)?;
    if file.metadata().map_err(io_error)?.len() > ZIP_LIMIT {
        return Err(LARGE);
    }
    Ok(())
}
pub(crate) fn pack_site(root: &str, out: &mut File) -> Result<()> {
    let dir = Dir::open(root)?;
    pack_selection(&dir, &names(&dir)?, out)
}
fn stage(
    dir: &Dir,
    leaf: &str,
    public: bool,
    build: impl FnOnce(&Dir) -> Result<()>,
) -> Result<()> {
    let to = dir.path().join(component(leaf)?);
    if fs::symlink_metadata(&to).is_ok() {
        return Err(STALE);
    }
    let key = format!(".ag-tree-{}", revision()?);
    let path = dir.path().join(&key);
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&path)
        .map_err(io_error)?;
    let result = (|| {
        let temp = child(dir, &key)?;
        build(&temp)?;
        if public {
            temp.0
                .set_permissions(fs::Permissions::from_mode(0o755))
                .map_err(io_error)?
        }
        rename(&path, &to)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(path);
    }
    result
}
fn write_entry(
    root: &Dir,
    key: &str,
    public: bool,
    src: Option<(&mut dyn Read, u64)>,
) -> Result<()> {
    let mut at = Dir(root.0.try_clone().map_err(io_error)?);
    let mut parts = key.split('/').peekable();
    while let Some(segment) = parts.next() {
        if segment.starts_with(".ag-") {
            return Err(BAD);
        }
        let dest = at.path().join(component(segment)?);
        if parts.peek().is_none() {
            if let Some((reader, size)) = src {
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&dest)
                    .map_err(io_error)?;
                if io::copy(&mut reader.take(size + 1), &mut file).map_err(io_error)? != size {
                    return Err(BAD);
                }
                if public && crate::static_site::allowed(key) {
                    file.set_permissions(fs::Permissions::from_mode(0o644))
                        .map_err(io_error)?
                }
                return Ok(());
            }
        }
        if let Err(e) = fs::create_dir(&dest) {
            if e.kind() != io::ErrorKind::AlreadyExists {
                return Err(io_error(e));
            }
        }
        at = child(&at, segment)?;
        if public {
            at.0.set_permissions(fs::Permissions::from_mode(0o755))
                .map_err(io_error)?
        }
    }
    Ok(())
}
pub(super) fn copy_folder(src: &Dir, name: &str, dir: &Dir, leaf: &str) -> Result<()> {
    let from = child(src, name)?;
    if fs::read_link(dir.path())
        .map_err(io_error)?
        .starts_with(fs::read_link(from.path()).map_err(io_error)?)
    {
        return Err((400, "不能将目录复制到自身内部"));
    }
    let public = dir.public_child(leaf);
    stage(dir, leaf, public, |temp| {
        walk(
            &from,
            &names(&from)?,
            "",
            &mut Budget {
                left: LIMIT,
                items: 0,
            },
            &mut |key, src| match src {
                Some((mut f, len)) => write_entry(temp, key, public, Some((&mut f, len))),
                None => write_entry(temp, key, public, None),
            },
        )
    })
}
pub(super) fn unpack(dir: &Dir, leaf: &str, src: File, site: bool) -> Result<()> {
    if src.metadata().map_err(io_error)?.len() > ZIP_LIMIT {
        return Err(LARGE);
    }
    let mut zip = ZipArchive::new(src).map_err(|_| BAD)?;
    if zip.len() > 10000 {
        return Err(LARGE);
    }
    let public = site || dir.public_child(leaf);
    stage(dir, leaf, public, |temp| {
        let mut budget = Budget {
            left: LIMIT,
            items: 0,
        };
        for i in 0..zip.len() {
            let mut item = zip.by_index(i).map_err(|_| BAD)?;
            let key = item.name().trim_end_matches('/').to_owned();
            if item.is_symlink()
                || item.enclosed_name().is_none()
                || key.contains(['\\', ':'])
                || key.split('/').any(|p| component(p).is_err())
            {
                return Err(BAD);
            }
            let size = item.size();
            budget.charge(&key, size)?;
            let src = if item.is_dir() {
                None
            } else {
                Some((&mut item as &mut dyn Read, size))
            };
            write_entry(temp, &key, public, src)?;
        }
        Ok(())
    })
}
pub(crate) fn restore_site(root: &str, src: File) -> Result<()> {
    let (parent, leaf) = root.rsplit_once('/').ok_or(BAD)?;
    unpack(&Dir::open(parent)?, leaf, src, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_roundtrip_keeps_large_files_and_refuses_collisions() {
        let root = std::env::temp_dir().join(revision().unwrap());
        let source = root.join("source");
        fs::create_dir_all(source.join("assets")).unwrap();
        fs::write(source.join("index.html"), b"hello").unwrap();
        fs::write(source.join(".ag-upload-unfinished"), b"partial").unwrap();
        File::create_new(source.join("assets/large.png"))
            .unwrap()
            .set_len(5 * 1024 * 1024)
            .unwrap();
        let zip = root.join("archive.zip");
        pack_site(
            source.to_str().unwrap(),
            &mut File::create_new(&zip).unwrap(),
        )
        .unwrap();
        let target = root.join("copy");
        let restore = || restore_site(target.to_str().unwrap(), File::open(&zip).unwrap());
        restore().unwrap();
        assert_eq!(fs::read(target.join("index.html")).unwrap(), b"hello");
        assert_eq!(
            target.join("assets/large.png").metadata().unwrap().len(),
            5 * 1024 * 1024
        );
        assert!(!target.join(".ag-upload-unfinished").exists());
        assert_eq!(restore(), Err(STALE));
        fs::remove_dir_all(root).unwrap();
    }
}

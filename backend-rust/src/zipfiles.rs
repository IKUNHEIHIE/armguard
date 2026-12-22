use super::*;
use std::{collections::HashSet, io::Read};
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};
const MAX: usize = 1024;
const LIMIT: u64 = 64 * 1024 * 1024;
const LARGE: Error = Error(
    S::PAYLOAD_TOO_LARGE,
    "压缩包最多 1024 项，文件总大小上限 64 MiB",
);
const BAD: Error = Error(S::BAD_REQUEST, "ZIP 损坏、含不支持的类型或重复路径");
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    action: String,
    paths: Vec<String>,
    target: Option<String>,
}

struct Pack {
    zip: ZipWriter<fs::File>,
    count: usize,
    remaining: u64,
}
impl Pack {
    fn append(&mut self, path: &Path, key: String) -> Result<()> {
        self.count += 1;
        if self.count > MAX || key.len() > 2048 || key.split('/').count() > 32 {
            return Err(LARGE);
        }
        let meta = fs::symlink_metadata(path)?;
        let opt = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        if meta.is_dir() {
            self.zip
                .add_directory(format!("{key}/"), opt)
                .map_err(|_| BAD)?;
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                let child = entry.file_name().into_string().map_err(|_| INVALID)?;
                if !valid(&child) {
                    return Err(INVALID);
                }
                self.append(&entry.path(), format!("{key}/{child}"))?;
            }
        } else if meta.is_file() {
            self.remaining = self.remaining.checked_sub(meta.len()).ok_or(LARGE)?;
            self.zip.start_file(key, opt).map_err(|_| BAD)?;
            io::copy(&mut fs::File::open(path)?, &mut self.zip)?;
        } else {
            return Err(INVALID);
        }
        Ok(())
    }
}
fn extract(root: &Path, src: &Path, dest: &Path, target: &str) -> Result<usize> {
    if !src.is_file() || src.metadata()?.len() > LIMIT {
        return Err(LARGE);
    }
    let mut zip = ZipArchive::new(fs::File::open(src)?).map_err(|_| BAD)?;
    if zip.len() > MAX {
        return Err(LARGE);
    }
    let tmp = root.join(format!(".ag-{}", secret()));
    fs::create_dir(&tmp)?;
    let result = (|| {
        let mut remaining = LIMIT;
        let mut seen = HashSet::new();
        for n in 0..zip.len() {
            let mut f = zip.by_index(n).map_err(|_| BAD)?;
            let entry = f.name().trim_end_matches('/').to_owned();
            let final_name = format!("{target}/{entry}");
            if f.is_symlink()
                || f.enclosed_name().is_none()
                || entry.contains(':')
                || !entry.split('/').all(valid)
                || final_name.len() > 2048
                || final_name.split('/').count() > 32
                || !seen.insert(entry.clone())
            {
                return Err(INVALID);
            }
            let path = tmp.join(entry);
            if f.is_dir() {
                fs::create_dir_all(path)?;
                continue;
            }
            if f.size() > remaining {
                return Err(LARGE);
            }
            fs::create_dir_all(path.parent().ok_or(INVALID)?)?;
            let mut out = fs::File::create_new(&path).map_err(|_| BAD)?;
            let size = f.size();
            let written =
                io::copy(&mut f.by_ref().take(remaining + 1), &mut out).map_err(|_| BAD)?;
            if written != size {
                return Err(BAD);
            }
            remaining -= written;
        }
        fs::rename(&tmp, dest)?;
        Ok(zip.len())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(tmp);
    }
    result
}
fn execute(root: &Path, req: Batch) -> Result<Value> {
    if req.paths.is_empty() || req.paths.len() > 100 {
        return Err(Error::invalid("请选择 1 至 100 项"));
    }
    let mut items = Vec::new();
    let mut names = HashSet::new();
    for path in &req.paths {
        let src = resolve(root, path, false)?;
        let base = src
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(INVALID)?
            .to_string();
        if !names.insert(base.clone())
            || items
                .iter()
                .any(|(p, _): &(PathBuf, String)| src.starts_with(p) || p.starts_with(&src))
        {
            return Err(CONFLICT);
        }
        items.push((src, base));
    }
    let target = req.target.as_deref().unwrap_or_default();
    let n = match req.action.as_str() {
        "zip" => {
            if !target.to_ascii_lowercase().ends_with(".zip") {
                return Err(Error::invalid("请使用 .zip 文件名"));
            }
            let dest = resolve(root, target, true)?;
            let (tmp, file) = Temporary::create(root)?;
            let mut pack = Pack {
                zip: ZipWriter::new(file),
                count: 0,
                remaining: LIMIT,
            };
            for (src, name) in items {
                pack.append(&src, name)?
            }
            let file = pack.zip.finish().map_err(|_| BAD)?;
            if file.metadata()?.len() > LIMIT {
                return Err(LARGE);
            }
            file.sync_all()?;
            tmp.install(&dest, false)?;
            pack.count
        }
        "extract" if items.len() == 1 => {
            extract(root, &items[0].0, &resolve(root, target, true)?, target)?
        }
        "move" | "trash" => {
            let mut entries = vec![];
            for (i, (src, name)) in items.iter().enumerate() {
                let dest = if req.action == "move" {
                    let path = if target.is_empty() {
                        name.clone()
                    } else {
                        format!("{target}/{name}")
                    };
                    let dest = resolve(root, &path, true)?;
                    if items.iter().any(|(p, _)| dest.starts_with(p)) {
                        return Err(INVALID);
                    }
                    dest
                } else {
                    let bin = root.join("trash").join(secret());
                    fs::create_dir_all(&bin)?;
                    fs::write(bin.join("original"), &req.paths[i])?;
                    bin.join("item")
                };
                entries.push((src, dest))
            }
            for (i, (src, dest)) in entries.iter().enumerate() {
                if let Err(e) = fs::rename(src, dest) {
                    for (old, new) in entries[..i].iter().rev() {
                        let _ = fs::rename(new, old);
                    }
                    return Err(e.into());
                }
            }
            entries.len()
        }
        _ => return Err(INVALID),
    };
    Ok(json!({"count":n}))
}
pub async fn batch(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Json(req): Json<Batch>,
) -> Api {
    user.admin()?;
    let name = format!(
        "{} · {} · {}",
        req.action,
        req.paths.len(),
        req.target.as_deref().unwrap_or_default()
    );
    let result = workspace(&db, move |root| execute(root, req)).await;
    ok(record(&db, user, "file_batch", name, result).await?)
}

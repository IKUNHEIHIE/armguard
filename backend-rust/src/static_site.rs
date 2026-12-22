//! Shared by the workspace reader and the website broker. Only static public files.
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{collections::BTreeMap, fs, path::Path};
pub type Assets = BTreeMap<String, String>;
const LIMIT: usize = 4 * 1024 * 1024;
const BAD: &str = "仅支持包含 index.html 的公开静态目录，请移除隐藏文件、链接和不支持的类型";
const LARGE: &str = "目录最多 512 个文件、4 MiB，路径最多 512 字节、16 层";

pub(crate) fn allowed(name: &str) -> bool {
    name.len() <= 512
        && name.split('/').count() <= 16
        && name.split('/').all(|s| {
            !s.is_empty()
                && !s.starts_with('.')
                && !s.contains('\\')
                && !s.chars().any(char::is_control)
        })
        && matches!(
            name.rsplit_once('.')
                .map(|(_, ext)| ext.to_ascii_lowercase())
                .as_deref(),
            Some(
                "html"
                    | "htm"
                    | "css"
                    | "js"
                    | "mjs"
                    | "json"
                    | "png"
                    | "webp"
                    | "jpg"
                    | "jpeg"
                    | "svg"
                    | "gif"
                    | "ico"
                    | "avif"
                    | "woff"
                    | "woff2"
                    | "ttf"
                    | "webmanifest"
                    | "txt"
                    | "xml"
                    | "wasm"
            )
        )
}
fn collect(
    root: &Path,
    dir: &Path,
    assets: &mut Assets,
    left: &mut usize,
    entries: &mut usize,
) -> Result<(), &'static str> {
    for entry in fs::read_dir(dir).map_err(|_| BAD)? {
        let path = entry.map_err(|_| BAD)?.path();
        if root.starts_with("/www/wwwroot")
            && path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s == ".armguard-trash" || s.starts_with(".ag-"))
        {
            continue;
        }
        *entries += 1;
        let rel = path
            .strip_prefix(root)
            .map_err(|_| BAD)?
            .to_str()
            .ok_or(BAD)?;
        if *entries > 1024 || rel.len() > 512 || rel.split('/').count() > 16 {
            return Err(LARGE);
        }
        let meta = fs::symlink_metadata(&path).map_err(|_| BAD)?;
        if meta.is_dir() && !rel.split('/').any(|s| s.starts_with('.')) {
            collect(root, &path, assets, left, entries)?;
        } else if meta.is_file() && allowed(rel) {
            if meta.len() > *left as u64 || assets.len() >= 512 {
                return Err(LARGE);
            }
            let bytes = fs::read(&path).map_err(|_| BAD)?;
            *left = left.checked_sub(bytes.len()).ok_or(LARGE)?;
            assets.insert(rel.to_owned(), STANDARD.encode(bytes));
        } else {
            return Err(BAD);
        }
    }
    Ok(())
}
pub fn read(root: &Path) -> Result<Assets, &'static str> {
    let mut assets = Assets::new();
    let mut left = LIMIT;
    collect(root, root, &mut assets, &mut left, &mut 0)?;
    if assets.get("index.html").is_none_or(String::is_empty) {
        return Err(BAD);
    }
    Ok(assets)
}
#[allow(dead_code)]
pub fn publish(dir: &Path, assets: &Assets) -> std::io::Result<()> {
    use std::io::{Error, Write};
    let bad = || Error::other(BAD);
    if assets.len() > 512 || assets.get("index.html").is_none_or(String::is_empty) {
        return Err(bad());
    }
    let mut left = LIMIT;
    for (name, data) in assets {
        if !allowed(name) {
            return Err(bad());
        }
        let bytes = STANDARD.decode(data).map_err(|_| bad())?;
        left = left.checked_sub(bytes.len()).ok_or_else(bad)?;
        let dest = dir.join(name);
        fs::create_dir_all(dest.parent().ok_or_else(bad)?)?;
        let mut f = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(dest)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    #[test]
    fn static_paths() {
        assert!(super::allowed("assets/app-01.js"));
        for name in [
            "../bad.css",
            "/.env",
            "assets/.secret.json",
            "a\\b.css",
            "file.php",
            "/index.html",
            "assets//index.html",
        ] {
            assert!(!super::allowed(name))
        }
    }
}

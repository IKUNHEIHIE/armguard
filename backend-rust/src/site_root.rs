//! Persistent public site roots are independent of the Nginx config revision.
use super::{failure, file, revision, static_site, Failure, Result};
use std::{fs, io, os::unix::fs::MetadataExt, path::Path};

const BASE: &str = "/www/wwwroot";
const INVALID: Failure = (400, "根目录无效，请检查路径和权限");
const EXISTS: Failure = (409, "根目录已存在，未覆盖原文件");

pub fn validate(path: &str) -> Result<()> {
    let rel = path.strip_prefix("/www/wwwroot/").ok_or(INVALID)?;
    if rel.len() > 960
        || rel.split('/').count() > 16
        || !rel.split('/').all(|leaf| {
            leaf.len() <= 200
                && leaf
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && leaf
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
    {
        return Err(INVALID);
    }
    Ok(())
}

fn verify_dir(path: &str) -> Result<()> {
    let m = fs::symlink_metadata(path).map_err(|_| INVALID)?;
    if !m.is_dir() || m.uid() != 0 || m.mode() & 0o022 != 0 || m.mode() & 1 == 0 {
        return Err(INVALID);
    }
    Ok(())
}

pub fn existing(root: &str) -> Result<()> {
    validate(root)?;
    let mut path = String::new();
    for part in root.split('/').skip(1) {
        path.push('/');
        path.push_str(part);
        verify_dir(&path)?;
    }
    let idx = Path::new(root).join("index.html");
    if fs::symlink_metadata(idx).is_ok_and(|m| !m.is_file() || m.mode() & 0o004 == 0) {
        return Err(INVALID);
    }
    Ok(())
}

fn homepage(domain: &str) -> String {
    // The domain has already passed the strict ASCII DNS label check.
    include_str!("welcome.html").replace("{{domain}}", domain)
}

pub fn create(
    root: &str,
    domain: &str,
    assets: Option<&static_site::Assets>,
    welcome: bool,
    archive: Option<fs::File>,
) -> Result<()> {
    validate(root)?;
    if !root
        .rsplit_once('/')
        .is_some_and(|(parent, _)| parent == BASE)
    {
        return Err(INVALID);
    }
    for dir in ["/www", BASE] {
        if let Err(e) = fs::create_dir(dir) {
            if e.kind() != io::ErrorKind::AlreadyExists {
                return Err(failure(e));
            }
        }
        verify_dir(dir)?;
    }
    if fs::symlink_metadata(root).is_ok() {
        return Err(EXISTS);
    }
    if let Some(src) = archive {
        return super::admin::system_files::tree::restore_site(root, src);
    }
    // Stage privately named files in the same parent. Never adopt an existing
    // directory, even if it appears between the initial check and publication.
    let stage = format!("{BASE}/.ag-create-{}", revision()?);
    fs::create_dir(&stage).map_err(failure)?;
    let prepared = (|| {
        if let Some(assets) = assets {
            static_site::publish(Path::new(&stage), assets).map_err(|_| super::BAD)?;
        } else if welcome {
            file(
                &format!("{stage}/404.html"),
                include_bytes!("not_found.html"),
                0o644,
            )?;
            file(
                &format!("{stage}/index.html"),
                homepage(domain).as_bytes(),
                0o644,
            )?;
        }
        rustix::fs::renameat_with(
            rustix::fs::CWD,
            stage.as_str(),
            rustix::fs::CWD,
            root,
            rustix::fs::RenameFlags::NOREPLACE,
        )
        .map_err(|e| {
            if e == rustix::io::Errno::EXIST {
                EXISTS
            } else {
                failure(e.into())
            }
        })
    })();
    if prepared.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    prepared
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths_and_homepage() {
        for path in [
            "/www/wwwroot/",
            "/www/wwwroot/../etc",
            "/www/wwwroot/.hidden",
            "/www/wwwroot/site;",
            "/var/www/other",
            "/www/wwwroot/a/../b",
            "/www/wwwroot/site\n",
        ] {
            assert!(validate(path).is_err());
        }
        assert!(validate("/www/wwwroot/blog.example.com").is_ok());
        assert!(homepage("blog.example.com").contains("blog.example.com"));
    }
}

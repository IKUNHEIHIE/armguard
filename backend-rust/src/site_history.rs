//! Configuration-only snapshots. Never accept a client-supplied path or raw configuration.
use crate::{
    failure, file, for_listener, path, render, shared_443, trusted, Result, Site, CONFLICT, DIR,
    IO, PREFIX, WWW,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

pub const DRIFT: crate::Failure = (
    409,
    "检测到面板外修改，请预览差异后确认替换；原配置将保留在版本历史中",
);
pub const INCOMPATIBLE: crate::Failure = (
    409,
    "域名、证书状态、目录或站点类型已改变，无法仅回退 Nginx 配置",
);
const KEEP: usize = 10;

fn folder(domain: &str) -> PathBuf {
    Path::new(DIR).join(".history").join(domain)
}
fn records(domain: &str) -> Result<Vec<String>> {
    let dir = folder(domain);
    if !dir.try_exists().map_err(failure)? {
        return Ok(vec![]);
    }
    if !trusted(&dir) || !trusted(dir.parent().ok_or(IO)?) {
        return Err(IO);
    }
    let mut ids = vec![];
    for ent in fs::read_dir(dir).map_err(failure)? {
        let ent = ent.map_err(failure)?;
        let id = ent.file_name().to_string_lossy().into_owned();
        if id.split_once('_').is_some_and(|(t, h)| {
            t.parse::<u64>().is_ok() && h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())
        }) {
            ids.push(id)
        }
    }
    ids.sort_unstable_by(|a, b| b.cmp(a));
    Ok(ids)
}

pub fn history(domain: &str) -> Result<Value> {
    Ok(json!(records(domain)?
        .into_iter()
        .map(
            |id| json!({"id":id,"time":id.split('_').next().unwrap().parse::<u64>().unwrap()/1000})
        )
        .collect::<Vec<_>>()))
}

pub fn remember(domain: &str, bytes: &[u8]) -> Result<()> {
    let dir = folder(domain);
    for p in [dir.parent().ok_or(IO)?, &dir] {
        if !p.exists() {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(p)
                .map_err(failure)?
        }
        if !trusted(p) || !p.is_dir() {
            return Err(IO);
        }
    }
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| IO)?
        .as_millis();
    let hash = format!("{:x}", Sha256::digest(bytes));
    if records(domain)?
        .first()
        .is_some_and(|id| id.ends_with(&hash))
    {
        return Ok(());
    }
    let id = format!("{time}_{hash}");
    file(dir.join(id).to_str().ok_or(IO)?, bytes, 0o600)?;
    for old in records(domain)?.iter().skip(KEEP) {
        fs::remove_file(dir.join(old)).map_err(failure)?
    }
    Ok(())
}

pub fn recover(site: &Site, id: &str) -> Result<(Site, String)> {
    if !records(&site.domain)?.iter().any(|v| v == id) {
        return Err(CONFLICT);
    }
    let p = folder(&site.domain).join(id);
    if !trusted(&p) {
        return Err(IO);
    }
    let text = fs::read_to_string(p).map_err(failure)?;
    if id.split_once('_').ok_or(IO)?.1 != format!("{:x}", Sha256::digest(text.as_bytes())) {
        return Err(IO);
    }
    let (meta, body) = text.split_once('\n').ok_or(IO)?;
    let old: Site = serde_json::from_str(meta.strip_prefix(PREFIX).ok_or(IO)?).map_err(|_| IO)?;
    if old.domain != site.domain
        || old.aliases != site.aliases
        || old.tls != site.tls
        || old.root != site.root
        || old.is_proxy() != site.is_proxy()
        || old.bundle != site.bundle
        || old.revision.len() != 36
    {
        return Err(INCOMPATIBLE);
    }
    Ok((old, body.to_owned()))
}

pub fn restored(site: &Site, old_rev: &str, body: &str) -> Result<String> {
    let body = body.replace(
        &format!("{WWW}/{old_rev}"),
        &format!("{WWW}/{}", site.revision),
    );
    let body = body.replace(shared_443::LOCAL, shared_443::DIRECT);
    let conf = format!(
        "{PREFIX}{}\n{body}",
        serde_json::to_string(site).map_err(|_| IO)?
    );
    for_listener(site, conf)
}

pub fn current(site: &Site) -> Result<String> {
    let p = path(&site.domain);
    if !trusted(Path::new(&p)) || fs::metadata(&p).map_err(failure)?.len() > 512 * 1024 {
        return Err(IO);
    }
    fs::read_to_string(p).map_err(failure)
}
pub fn custom(site: &Site, text: &str) -> bool {
    render(site)
        .and_then(|conf| for_listener(site, conf))
        .map_or(true, |expected| {
            if expected == text {
                return false;
            }
            // Older generated TLS blocks only served ACME challenges over HTTP.
            let line = format!(
                "    location ^~ /.well-known/acme-challenge/ {{ root {}; }}\n",
                crate::ACME
            );
            !site.tls
                || !expected
                    .rsplit_once(&line)
                    .is_some_and(|(a, b)| format!("{a}{b}") == text)
        })
}

fn digest(before: &str, after: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(before);
    hash.update([0]);
    hash.update(after);
    format!("{:x}", hash.finalize())
}

pub fn review(
    old: Option<&Site>,
    next: Option<&Site>,
    conf: Option<&str>,
    preview: bool,
    confirm: Option<&str>,
) -> Result<(Option<Value>, Option<String>)> {
    let prior = old.map(current).transpose()?;
    let before = prior.as_deref().unwrap_or("");
    let changed = old.is_some_and(|site| custom(site, before));
    let after = conf.unwrap_or("");
    // Each invocation allocates a new asset directory. Bind approval to everything
    // except that random identifier, including the exact old file and pinned IP.
    let normalized = next.map_or(String::new(), |s| after.replace(&s.revision, "<revision>"));
    let token = digest(before, &normalized);
    if !preview {
        if confirm.is_some_and(|value| value != token) {
            return Err(CONFLICT);
        }
        if changed && confirm.is_none() {
            return Err(DRIFT);
        }
        return Ok((None, prior));
    }
    let hide_meta = |s: &str| {
        s.split_once('\n')
            .map(|(_, body)| body.to_owned())
            .unwrap_or_default()
    };
    Ok((
        Some(
            json!({"before":hide_meta(before),"after":hide_meta(after),"confirm":token,"external":changed}),
        ),
        prior,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_is_bound_to_both_files() {
        assert_ne!(digest("abc", "def"), digest("abcd", "ef"));
        assert_ne!(digest("abc", "def"), digest("abc", "def2"));
    }
}

//! Broker boundary for optional extensions. Keep the existing certificate
//! references visible even when the plugin is omitted from a local build.
use crate::{protocol::Admin, Result, Site};
use serde_json::Value;
use std::{fs, path::Path};

const ROOT: &str = "/var/lib/armguard-xray";
const SNIPPET: &str = "/etc/nginx/modules-enabled/zz-armguard-443.conf";
#[cfg(feature = "xray")]
#[path = "xray/mod.rs"]
mod xray;
#[cfg(feature = "xray")]
pub(crate) use xray::{certs::renew, diagnostic, handle, shared::website};

fn shared_config() -> Result<bool> {
    let path = Path::new(SNIPPET);
    Ok(path.try_exists().map_err(|_| crate::IO)? || path.is_symlink())
}

fn checked_site(domain: &str, revision: Option<&str>) -> Result<Site> {
    if !crate::domain_valid(domain) {
        return Err(crate::BAD);
    }
    let site = crate::load(domain)?;
    if Some(site.revision.as_str()) != revision || site.tls || !site.enabled {
        return Err(crate::CONFLICT);
    }
    Ok(site)
}

fn owners() -> Result<String> {
    crate::text(
        "/usr/bin/timeout",
        &["-k", "2", "4", "/usr/bin/ss", "-H", "-lntp", "sport = :443"],
    )
    .ok_or((502, "无法检查 443 端口占用"))
}

pub fn available() -> Value {
    serde_json::json!({"xray":cfg!(feature = "xray")})
}

// An ordinary HTTPS site needs neither the plugin lock nor an Xray inventory.
pub fn prepare_https(r: Admin) -> Result<Value> {
    #[cfg(feature = "xray")]
    if shared_config()? {
        return xray::prepare(r);
    }
    #[cfg(not(feature = "xray"))]
    if shared_config()? {
        return Err(DISABLED);
    }
    let _site = checked_site(&r.target, r.revision.as_deref())?;
    let listeners = owners()?;
    if listeners.lines().any(|l| !l.contains("\"nginx\"")) {
        #[cfg(feature = "xray")]
        if xray::enabled() {
            // A migration can change listeners. Revalidate ownership under the plugin lock.
            return xray::prepare(r);
        }
        return Err((409, "443 已被其他服务占用，请先检查端口或启用共享 443"));
    }
    Ok(Value::Null)
}

#[cfg(not(feature = "xray"))]
const DISABLED: crate::Failure = (409, "此构建不包含 Xray 管理插件，请安装完整版本");
#[cfg(not(feature = "xray"))]
pub fn handle(_: Admin) -> Result<Value> {
    Err(DISABLED)
}
#[cfg(not(feature = "xray"))]
pub fn diagnostic() -> Result<Value> {
    Err(DISABLED)
}
#[cfg(not(feature = "xray"))]
pub fn renew() -> Result<()> {
    if Path::new(ROOT).join("enabled").is_file() {
        Err(DISABLED)
    } else {
        Ok(())
    }
}
#[cfg(not(feature = "xray"))]
pub fn website(site: &Site, conf: String) -> Result<String> {
    if site.tls && shared_config()? {
        Err(DISABLED)
    } else {
        Ok(conf)
    }
}

pub fn affected(domain: &str) -> Vec<String> {
    let mut out = vec![];
    let Ok(entries) = fs::read_dir(ROOT) else {
        return out;
    };
    for entry in entries.flatten() {
        if !entry.path().join("managed").is_file() {
            continue;
        }
        let Ok(buf) = fs::read(entry.path().join("metadata")) else {
            continue;
        };
        let Ok(meta) = serde_json::from_slice::<Value>(&buf) else {
            continue;
        };
        if let Some(nodes) = meta["nodes"].as_object() {
            for n in nodes.values() {
                if n["cert"] == format!("acme/{domain}") {
                    out.push(n["name"].as_str().unwrap_or_default().into())
                }
            }
        }
    }
    out
}

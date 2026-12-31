//! Read and validate only ArmGuard-generated SNI routes. Website operations
//! must remain available when the optional management plugin is not running.
use crate::{domain_valid, trusted, Failure, Result, IO};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};
pub(crate) const SNIPPET: &str = "/etc/nginx/modules-enabled/zz-armguard-443.conf";
const HEADER: &str = "# ArmGuard HTTPS mux ";
pub(crate) const DIRECT: &str = "    listen 443 ssl;\n    listen [::]:443 ssl;";
pub(crate) const LOCAL: &str = "    listen unix:/run/armguard-site-443.sock ssl proxy_protocol;\n    set_real_ip_from unix:;\n    real_ip_header proxy_protocol;\n    port_in_redirect off;";
pub(crate) const COLLISION: Failure = (
    409,
    "共享 443 需要独立的 SNI。请使用与网站、别名及其他节点不同的域名",
);
pub(crate) const DRIFT: Failure = (
    409,
    "共享 443 配置已变更或由其他实例管理，请核对 Nginx 配置",
);
#[derive(Serialize, Deserialize, PartialEq, Default)]
pub(crate) struct Routes {
    pub(crate) unit: String,
    pub(crate) names: BTreeMap<String, u16>,
}
impl Routes {
    pub(crate) fn check(&self, site: &crate::Site) -> Result<()> {
        if std::iter::once(&site.domain)
            .chain(&site.aliases)
            .any(|n| self.names.contains_key(n))
        {
            return Err(COLLISION);
        }
        Ok(())
    }
    pub(crate) fn config(&self) -> Result<String> {
        let mut out = format!("{HEADER}{}\n", serde_json::to_string(self).map_err(|_| IO)?);
        out.push_str("stream {\n    map $ssl_preread_server_name $ag443 {\n        default unix:/run/armguard-site-443.sock;\n");
        for (name, port) in &self.names {
            if !domain_valid(name) || *port < 1024 {
                return Err(DRIFT);
            }
            out.push_str(&format!("        {name} 127.0.0.1:{port};\n"));
        }
        out.push_str("    }\n    server {\n        listen 443;\n        listen [::]:443;\n        ssl_preread on;\n        proxy_protocol on;\n        proxy_connect_timeout 3s;\n        proxy_pass $ag443;\n    }\n}\n");
        Ok(out)
    }
}
pub(crate) fn current() -> Result<Option<Routes>> {
    let path = Path::new(SNIPPET);
    if !path.try_exists().map_err(|_| DRIFT)? && !path.is_symlink() {
        return Ok(None);
    }
    if !trusted(path) || fs::metadata(path).map_err(|_| DRIFT)?.len() > 512 * 1024 {
        return Err(DRIFT);
    }
    let src = fs::read_to_string(path).map_err(|_| DRIFT)?;
    let routes: Routes = serde_json::from_str(
        src.lines()
            .next()
            .and_then(|s| s.strip_prefix(HEADER))
            .ok_or(DRIFT)?,
    )
    .map_err(|_| DRIFT)?;
    if routes.config()? != src {
        return Err(DRIFT);
    }
    Ok(Some(routes))
}

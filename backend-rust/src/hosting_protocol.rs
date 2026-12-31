use serde::{Deserialize, Serialize};

// Framing for binary requests: NUL, one JSON line, then an optional raw chunk.
pub const PART_SIZE: usize = 4 * 1024 * 1024;
pub const HEADER_MAX: usize = 8192;

pub mod website_firewall {
    pub const HTTP: &str = "系统防火墙限制或转发了 TCP 80，请检查端口规则和端口转发后重试";
    pub const HTTPS: &str = "系统防火墙限制或转发了 TCP 443，请检查端口规则和端口转发后重试";
    pub const FULL: &str = "系统防火墙规则数量已达上限，请合并端口规则后重试";
    pub const FAILED: &str = "无法更新系统防火墙，请检查防火墙状态和规则后重试";
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transfer {
    pub action: String,
    pub path: String,
    pub name: String,
    pub size: u64,
    #[serde(default)]
    pub offset: u64,
    pub id: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Admin {
    pub op: String,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub target: String,
    pub content: Option<String>,
    pub revision: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SiteRules {
    pub directives: String,
    pub paths: Vec<PathRule>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathRule {
    pub from: String,
    pub to: String,
    pub mode: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agree_tos: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rules: Option<SiteRules>,
    pub action: String,
    pub domain: String,
    pub revision: Option<String>,
    pub html: Option<String>,
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    pub enabled: Option<bool>,
    pub route: Option<String>,
    pub directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aliases: Option<Vec<String>>,
    #[serde(default)]
    pub adopt: bool,
    pub welcome: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remark: Option<String>,
    pub assets: Option<crate::static_site::Assets>,
}

impl Request {
    pub fn certificate_job(&self) -> bool {
        matches!(self.action.as_str(), "issue" | "renew" | "test")
    }

    pub fn valid(&self) -> bool {
        if self.agree_tos.is_some() && self.action != "issue" {
            return false;
        }
        if self
            .remark
            .as_ref()
            .is_some_and(|s| s.chars().count() > 100 || s.chars().any(char::is_control))
        {
            return false;
        }
        if self
            .aliases
            .as_ref()
            .is_some_and(|names| !aliases_valid(&self.domain, names))
            || (self.adopt && (self.root.is_none() || self.assets.is_some()))
        {
            return false;
        }
        if self.root.is_some()
            && (!matches!(self.action.as_str(), "create" | "update")
                || self.directory.is_some()
                || self.html.is_some()
                || self.upstream.is_some()
                || self.port.is_some())
        {
            return false;
        }
        if let Some(target) = &self.upstream {
            if !matches!(self.action.as_str(), "create" | "update")
                || self.port.is_some()
                || self.directory.is_some()
                || self.assets.is_some()
                || self.html.is_some()
                || target.len() > 1024
            {
                return false;
            }
        }
        if self.action == "list" {
            return self.domain.is_empty();
        }
        (self.certificate_job()
            || matches!(
                self.action.as_str(),
                "create"
                    | "update"
                    | "rules"
                    | "toggle"
                    | "force_https"
                    | "remove"
                    | "read"
                    | "snapshot"
                    | "access_log"
                    | "error_log"
            ))
            && domain_valid(&self.domain)
            && self
                .route
                .as_deref()
                .is_none_or(|s| matches!(s, "plain" | "spa" | "html" | "php" | "socket"))
    }
}

pub fn aliases_valid(domain: &str, names: &[String]) -> bool {
    names.len() <= 19
        && names
            .iter()
            .enumerate()
            .all(|(i, s)| domain_valid(s) && s != domain && !names[..i].contains(s))
}
pub fn domain_valid(domain: &str) -> bool {
    domain.len() <= 200
        && domain.contains('.')
        && domain.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
        && domain
            .rsplit('.')
            .next()
            .is_some_and(|tld| tld.bytes().any(|c| c.is_ascii_lowercase()))
}

#[derive(Serialize, Deserialize)]
pub struct Reply {
    pub code: u16,
    pub message: String,
    pub data: serde_json::Value,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceRequest {
    pub unit: String,
    pub operation: String,
}
impl ServiceRequest {
    pub fn allowed(&self) -> bool {
        matches!(
            (self.unit.as_str(), self.operation.as_str()),
            ("", "list")
                | ("nginx.service", "start" | "reload")
                | ("docker.service", "start")
                | ("certbot.timer", "start" | "stop" | "restart")
                | ("armguard-inventory.timer", "start" | "stop" | "restart")
                | ("armguard-inventory.service", "start")
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_units_only() {
        for (unit, op) in [
            ("ssh.service", "stop"),
            ("nginx.service", "restart"),
            ("*.timer", "start"),
            ("docker.service", "stop"),
            ("armguard-inventory.timer", "enable"),
        ] {
            assert!(!ServiceRequest {
                unit: unit.into(),
                operation: op.into()
            }
            .allowed())
        }
    }
    #[test]
    fn require_plain_dns_names() {
        for name in [
            "localhost",
            "a.b;",
            "127.0.0.1",
            "a..b",
            "*.site.org",
            "a.test\n",
            "-d.test",
            "a-.dev",
            "../a.cn",
            "a.com:80",
        ] {
            assert!(!domain_valid(name), "{name}");
        }
        assert!(domain_valid("blog-2.example.org"));
    }
}

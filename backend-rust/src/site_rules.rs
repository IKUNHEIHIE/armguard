//! Compile the small per-site rule set. Never interpolate unparsed nginx fragments.
use super::{domain_valid, protocol::SiteRules, Result};
use std::collections::HashSet;
const INVALID: (u16, &str) = (422, "网站规则无效");

fn path(s: &str) -> bool {
    s.starts_with('/')
        && s.len() <= 512
        && !s.contains("//")
        && !s.split('/').any(|part| part.starts_with('.'))
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-_.".contains(&b))
}
fn destination(s: &str) -> bool {
    if path(s) {
        return true;
    }
    let Some(rest) = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
    else {
        return false;
    };
    let (host, suffix) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    domain_valid(host) && (suffix.is_empty() || path(suffix))
}
fn number(s: &str, suffix: char, limit: u32) -> bool {
    s.strip_suffix(suffix).is_some_and(|n| {
        n.bytes().all(|c| c.is_ascii_digit())
            && n.len() <= 5
            && n.parse::<u32>().is_ok_and(|n| (1..=limit).contains(&n))
    })
}
pub(super) fn render(rules: &SiteRules) -> Result<String> {
    if rules.directives.len() > 2048 || rules.paths.len() > 16 {
        return Err(INVALID);
    }
    let mut names = HashSet::new();
    let mut result = String::new();
    for line in rules
        .directives
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
    {
        let mut args = line
            .strip_suffix(';')
            .ok_or(INVALID)?
            .split_ascii_whitespace();
        let (Some(key), Some(value), None) = (args.next(), args.next(), args.next()) else {
            return Err(INVALID);
        };
        if !names.insert(key)
            || !match key {
                "client_max_body_size" => number(value, 'm', 8192),
                "client_body_timeout" | "send_timeout" | "proxy_read_timeout" => {
                    number(value, 's', 3600)
                }
                "gzip" | "etag" => matches!(value, "on" | "off"),
                "expires" => {
                    matches!(value, "off" | "epoch")
                        || number(value, 'd', 365)
                        || number(value, 'h', 8760)
                }
                _ => false,
            }
        {
            return Err(INVALID);
        }
        result.push_str(&format!("{key} {value};\n    "));
    }
    let mut sources = HashSet::new();
    for rule in &rules.paths {
        if !path(&rule.from)
            || !sources.insert(&rule.from)
            || !destination(&rule.to)
            || rules.paths.iter().any(|other| other.from == rule.to)
        {
            return Err(INVALID);
        }
        let flag = match rule.mode.as_str() {
            "301" => "permanent",
            "302" => "redirect",
            "rewrite" if path(&rule.to) => "last",
            _ => return Err(INVALID),
        };
        let source = rule.from.replace('.', "[.]");
        result.push_str(&format!("rewrite ^{source}$ {} {flag};\n    ", rule.to));
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::PathRule;
    #[test]
    fn validated_site_rules() {
        let mut r = SiteRules {
            nginx: None,
            directives: "gzip on;\nclient_max_body_size 64m;".into(),
            paths: vec![PathRule {
                from: "/old.html".into(),
                to: "/new".into(),
                mode: "302".into(),
            }],
        };
        assert!(render(&r)
            .unwrap()
            .contains("rewrite ^/old[.]html$ /new redirect;"));
        for bad in [
            "include extra;",
            "gzip on; etag off;",
            "expires 999d;",
            "gzip on;\ngzip off;",
        ] {
            r.directives = bad.into();
            assert!(render(&r).is_err())
        }
        r.directives.clear();
        for bad in ["/old.html", "//other", "/.well-known/x", "/new\nx", "/../x"] {
            r.paths[0].to = bad.into();
            assert!(render(&r).is_err())
        }
    }
}

// Website configuration generation stays in the web broker.
#[path = "proxy_target.rs"]
mod proxy_target;
use proxy_target::Target;
#[path = "site_history.rs"]
mod site_history;
#[path = "site_options.rs"]
mod site_options;
#[path = "site_rules.rs"]
mod site_rules;
const WWW: &str = "/var/www/armguard-sites";
impl Site {
    fn set_rules(&mut self, mut rules: protocol::SiteRules) {
        self.nginx = rules.nginx.take();
        self.rules = Some(rules);
    }
    fn editable_rules(&self) -> Option<protocol::SiteRules> {
        let mut rules = self.rules.clone()?;
        rules.nginx = self.nginx.clone();
        Some(rules)
    }
    fn revision_content(&self) -> bool {
        !self.is_proxy() && self.root.is_none()
    }
    fn target(&self) -> Result<Option<Target>> {
        match (&self.upstream, self.port) {
            (Some(url), None) => Target::parse(url).map(Some),
            (None, Some(port)) => Target::parse(&format!("http://127.0.0.1:{port}")).map(Some),
            (None, None) => Ok(None),
            _ => Err(BAD),
        }
    }
}
fn content(site: &Site) -> String {
    if site.bundle {
        format!("{WWW}/{}", site.revision)
    } else {
        format!("{WWW}/{}.html", site.revision)
    }
}

fn body(site: &Site, proxy: Option<&str>, tuning: Option<&str>) -> String {
    if !site.enabled {
        return "location / { return 404; }".into();
    }
    if let Some(proxy) = proxy {
        let extra = match site.route.as_deref() {
            Some("php") => "proxy_intercept_errors on; error_page 404 = /index.php;",
            Some("socket") => {
                r#"proxy_set_header Connection "upgrade"; proxy_set_header Upgrade $http_upgrade; proxy_read_timeout 300s;"#
            }
            _ => "",
        };
        let extra = if tuning.is_some() && site.route.as_deref() == Some("socket") {
            r#"proxy_set_header Connection "upgrade"; proxy_set_header Upgrade $http_upgrade;"#
        } else {
            extra
        };
        let defaults = "        proxy_connect_timeout 5s;";
        let tuning = tuning.unwrap_or(defaults);
        let headers = if site.route.as_deref() == Some("socket") {
            ""
        } else {
            r#"proxy_set_header Connection ""; proxy_set_header Upgrade "";"#
        };
        format!(
            r#"location / {{
        {proxy}
        proxy_http_version 1.1;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $remote_addr;
        proxy_set_header X-Forwarded-Proto $scheme;
        {headers}
        {extra}
{tuning}
    }}"#
        )
    } else if let Some(root) = &site.root {
        let fallback = match site.route.as_deref() {
            Some("spa") => "/index.html",
            Some("html") => "$uri.html =404",
            _ => "=404",
        };
        format!(
            r#"root {root};
    index index.html;
    error_page 404 /404.html;
    location = /404.html {{ try_files $uri =404; }}
    autoindex off;
    disable_symlinks on;
    location ~ /[.] {{ return 404; }}
    location ~* [.]((php[0-9]?|phtml|cgi|py|sh|sql|bak|key|pem)(/|$)) {{ return 404; }}
    location = /index.html {{ try_files $uri =404; }}
    location / {{ try_files $uri $uri/ {fallback}; }}"#
        )
    } else if site.bundle {
        let fallback = match site.route.as_deref() {
            Some("spa") => "/index.html",
            Some("html") => "$uri.html =404",
            _ => "=404",
        };
        format!(
            "root {}; index index.html; location / {{ try_files $uri $uri/ {fallback}; }}",
            content(site)
        )
    } else {
        format!(
            r#"location = / {{ rewrite ^ /index.html last; }}
    location = /index.html {{ alias {}; default_type text/html; charset utf-8; }}
    location / {{ {} }}"#,
            content(site),
            if site.route.as_deref() == Some("spa") {
                "rewrite ^ /index.html last;"
            } else {
                "return 404;"
            }
        )
    }
}

fn render(site: &Site) -> Result<String> {
    let name = &site.domain;
    if let Some(root) = &site.root {
        validate_root(root)?;
    }
    if !protocol::aliases_valid(name, &site.aliases) {
        return Err(BAD);
    }
    let hosts = std::iter::once(name.as_str())
        .chain(site.aliases.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ");
    let meta = serde_json::to_string(site).map_err(|_| IO)?;
    let proxy = if site.enabled {
        site.target()?.map(|t| t.directives()).transpose()?
    } else {
        None
    };
    let extra = site
        .rules
        .as_ref()
        .map(site_rules::render)
        .transpose()?
        .unwrap_or_default();
    let tuning = site_options::options(site)
        .map(|options| site_options::proxy(options, site.route.as_deref() == Some("socket")))
        .transpose()?;
    let route = if site.enabled {
        format!("{extra}{}", body(site, proxy.as_deref(), tuning.as_deref()))
    } else {
        body(site, None, None)
    };
    let plain = if site.tls && site.enabled && site.force_https {
        let host = if site.aliases.is_empty() {
            name.as_str()
        } else {
            "$host"
        };
        format!("location / {{ add_header X-Content-Type-Options nosniff always; add_header Cache-Control no-store always; return 308 https://{host}$request_uri; }}")
    } else {
        route.clone()
    };
    let mut conf = format!(
        r#"{PREFIX}{meta}
server {{
    listen 80;
    listen [::]:80;
    server_name {hosts};
    access_log /var/log/nginx/armguard-{name}.access.log;
    error_log /var/log/nginx/armguard-{name}.error.log warn;
    add_header X-Content-Type-Options nosniff always;
    location ^~ /.well-known/acme-challenge/ {{ root {ACME}; }}
    {plain}
}}
"#
    );
    if site.tls {
        conf.push_str(&format!(
            r#"server {{
    listen 443 ssl;
    listen [::]:443 ssl;
    server_name {hosts};
    access_log /var/log/nginx/armguard-{name}.access.log;
    error_log /var/log/nginx/armguard-{name}.error.log warn;
    ssl_certificate /etc/letsencrypt/live/{name}/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/{name}/privkey.pem;
    ssl_protocols TLSv1.2 TLSv1.3;
    add_header X-Content-Type-Options nosniff always;
    location ^~ /.well-known/acme-challenge/ {{ root {ACME}; }}
    {route}
}}
"#
        ));
    }
    site_options::tune(site, conf)
}

fn for_listener(site: &crate::Site, conf: String) -> Result<String> {
    use shared_443::{current, DIRECT, LOCAL};
    if site.tls {
        if let Some(routes) = current()? {
            routes.check(site)?;
            if !conf.contains(DIRECT) || site_options::options(site).is_some_and(|o| o.http3) {
                return Err(site_options::MUX);
            }
            return Ok(conf.replace(DIRECT, LOCAL));
        }
    }
    Ok(conf)
}

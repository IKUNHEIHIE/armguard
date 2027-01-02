use axum::{http::header, routing::get, Router};

const ASSETS: &[(&str, &str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/assets.rs"));
const SPA_ROUTES: &[&str] = include!(concat!(env!("OUT_DIR"), "/spa_routes.rs"));

async fn index(db: &crate::db::Db, content: &'static [u8]) -> axum::body::Body {
    let title = db.run(|c| {
        Ok(c.query_row("SELECT tab_title FROM panel_settings WHERE singleton=1", [], |r| r.get::<_, String>(0))?)
    }).await.unwrap_or_default();
    if title.is_empty() {
        return content.into();
    }
    let escaped = title.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    String::from_utf8_lossy(content)
        .replacen("<title>MintPanel · 薄荷面板</title>", &format!("<title>{escaped}</title>"), 1)
        .into()
}

pub fn routes() -> Router<crate::db::Db> {
    let mut app = Router::new();
    for &(path, content_type, content) in ASSETS {
        let serve = get(move |axum::extract::State(db): axum::extract::State<crate::db::Db>, headers: axum::http::HeaderMap| async move {
            let local = headers
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|h| h.starts_with("127.0.0.1:"));
            (
                [
                    (header::CONTENT_TYPE, content_type),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    (
                        header::CONTENT_SECURITY_POLICY,
                        if local {
                            "default-src 'self'; script-src-elem 'self' blob:; img-src 'self' blob: data:; connect-src 'self' ws://127.0.0.1:*; style-src 'self' 'unsafe-inline'; base-uri 'self'; frame-ancestors 'none'; object-src 'none'; form-action 'self'"
                        } else {
                            "default-src 'self'; script-src-elem 'self' blob:; img-src 'self' blob: data:; style-src 'self' 'unsafe-inline'; base-uri 'self'; frame-ancestors 'none'; object-src 'none'; form-action 'self'"
                        },
                    ),
                ],
                if path == "/" { index(&db, content).await } else { content.into() },
            )
        });
        if path == "/" {
            // Explicit paths derived from frontend/src/v1/routes.json at build time:
            // missing assets and API calls still return 404.
            for &route in SPA_ROUTES {
                app = app.route(route, serve.clone());
            }
        }
        app = app.route(path, serve);
    }
    app
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spa_routes_synced_from_manifest_and_manifest_not_exposed() {
        assert!(!SPA_ROUTES.is_empty(), "SPA_ROUTES must be populated from routes.json");
        for expected in ["/monitor", "/tasks", "/backups", "/host-security", "/security", "/account"] {
            assert!(
                SPA_ROUTES.contains(&expected),
                "missing expected SPA route {expected} in {SPA_ROUTES:?}"
            );
        }
        let mut seen = std::collections::HashSet::new();
        for &route in SPA_ROUTES {
            assert!(route.starts_with('/') && route.len() > 1, "invalid route {route}");
            assert!(seen.insert(route), "duplicate SPA route {route}");
        }
        assert!(
            !ASSETS.iter().any(|(path, _, _)| *path == "/routes.json"),
            "routes.json must not be served publicly"
        );
    }
}

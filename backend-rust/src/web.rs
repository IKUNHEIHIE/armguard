use axum::{http::header, routing::get, Router};

const ASSETS: &[(&str, &str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/assets.rs"));

pub fn routes() -> Router {
    let mut app = Router::new();
    for &(path, content_type, content) in ASSETS {
        let serve = get(move |headers: axum::http::HeaderMap| async move {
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
                            "default-src 'self'; img-src 'self' blob: data:; connect-src 'self' ws://127.0.0.1:*; style-src 'self' 'unsafe-inline'; base-uri 'self'; frame-ancestors 'none'; object-src 'none'; form-action 'self'"
                        } else {
                            "default-src 'self'; img-src 'self' blob: data:; style-src 'self' 'unsafe-inline'; base-uri 'self'; frame-ancestors 'none'; object-src 'none'; form-action 'self'"
                        },
                    ),
                ],
                content,
            )
        });
        if path == "/" {
            // Explicit paths only: missing assets and API calls must still return 404.
            for route in [
                "/monitor",
                "/files",
                "/websites",
                "/store",
                "/docker",
                "/databases",
                "/terminal",
                "/backups",
                "/tasks",
                "/host-security",
                "/logs",
                "/security",
                "/account",
            ] {
                app = app.route(route, serve.clone());
            }
        }
        app = app.route(path, serve);
    }
    app
}

#![forbid(unsafe_code)]

mod archives;
mod auth;
mod databases;
mod db;
mod diagnostics;
mod docker;
mod entry;
mod error;
mod files;
mod hosting;
mod hosting_protocol;
mod jobs;
mod login_guard;
mod metrics;
mod monitor;
mod renewals;
mod notify;
mod operations;
mod ops_protocol;
mod schedules;
mod select;
mod sites;
mod static_site;
mod terminal;
mod tls;
mod vault;
mod web;

use axum::{extract::State, http::StatusCode, routing::get, Json, Router};
use metrics::{Host, Sample};
use serde_json::{json, Value};
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    signal::unix::{signal, SignalKind},
    sync::watch,
    task, time,
};

// Health probes and history collection should not keep the sampler in live mode.
static LIVE_VIEW: AtomicBool = AtomicBool::new(false);

type Latest = watch::Receiver<Sample>;
type Reply = Result<Json<Value>, (StatusCode, Json<Value>)>;

fn snapshot(latest: &Latest, field: fn(&Sample) -> &Value) -> Reply {
    LIVE_VIEW.store(true, Ordering::Relaxed);
    let sample = latest.borrow();
    if sample.taken.elapsed() > Duration::from_secs(5) {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"code":503, "message":"监控数据已过期", "data":null})),
        ));
    }
    Ok(Json(
        json!({"code":0, "message":"ok", "data":field(&sample)}),
    ))
}

async fn info(State(latest): State<Latest>) -> Reply {
    snapshot(&latest, |s| &s.info)
}

async fn overview(State(latest): State<Latest>) -> Reply {
    LIVE_VIEW.store(true, Ordering::Relaxed);
    let s = latest.borrow();
    if s.taken.elapsed() > Duration::from_secs(5) {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"code":503,"message":"监控数据已过期","data":null})),
        ));
    }
    Ok(Json(
        json!({"code":0,"message":"ok","data":{"host":s.info,"metrics":s.realtime}}),
    ))
}

async fn realtime(State(latest): State<Latest>) -> Reply {
    snapshot(&latest, |s| &s.realtime)
}

async fn health(State(latest): State<Latest>) -> StatusCode {
    if latest.borrow().taken.elapsed() > Duration::from_secs(5) {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::OK
    }
}

async fn sample_loop(host: Host, tx: watch::Sender<Sample>) -> io::Result<()> {
    let mut live_ticks = 2u8;
    loop {
        if LIVE_VIEW.swap(false, Ordering::Relaxed) {
            live_ticks = 10;
        }
        let delay = if live_ticks > 0 { 1 } else { 3 };
        live_ticks = live_ticks.saturating_sub(1);
        time::sleep(Duration::from_secs(delay)).await;
        let host = host.clone();
        let prev = tx.borrow().counters.clone();
        let result = task::spawn_blocking(move || host.sample(Some(&prev))).await?;
        match result {
            Ok(next) => {
                tx.send_replace(next);
            }
            Err(e) => eprintln!("sampling failed: {e}"),
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> error::Result<()> {
    let root = std::env::var_os("ARMGUARD_STATE_DIR")
        .ok_or_else(|| error::Error::invalid("请指定 ARMGUARD_STATE_DIR"))?;
    let root = std::path::Path::new(&root);
    match std::env::args().nth(1).as_deref() {
        Some("backup") => {
            println!("{}", jobs::snapshot(root, 0)?);
            return Ok(());
        }
        Some("reset-password") => return auth::reset_admin(root),
        Some("unlock-login") => return auth::unlock_login(root),
        Some("disable-2fa") => {
            if auth::disable_admin_2fa(root)? {
                println!("已关闭 admin 的双因素认证 (2FA)。");
            } else {
                println!("admin 当前未开启双因素认证 (2FA)。");
            }
            return Ok(());
        }
        Some(_) => return Err(error::Error::invalid("未知维护命令")),
        None => {}
    }
    let db = db::Db::open(root)?;
    auth::bootstrap(&db).await?;
    jobs::recover(&db).await?;
    let host = Host::read()?;
    tokio::spawn(schedules::worker(db.clone()));
    tokio::spawn(notify::worker(db.clone()));
    let (tx, rx) = watch::channel(host.sample(None)?);
    tokio::spawn(monitor::worker(db.clone(), rx.clone()));
    let protected = Router::new()
        .route("/api/v1/system/overview", get(overview))
        .route("/api/v1/system/info", get(info))
        .route("/api/v1/system/monitor/realtime", get(realtime))
        .with_state(rx.clone())
        .route("/api/v1/setup", get(hosting::setup))
        .route("/api/v1/monitor", get(monitor::read).post(monitor::change))
        .route(
            "/api/v1/security",
            get(auth::security).post(auth::update_security),
        )
        .route("/api/v1/security/factor", axum::routing::post(auth::factor))
        .route("/api/v1/auth/user-info", get(auth::user_info))
        .route("/api/v1/auth/logout", axum::routing::post(auth::logout))
        .route(
            "/api/v1/auth/password",
            axum::routing::put(auth::change_password),
        )
        .route(
            "/api/v1/users/readonly",
            axum::routing::post(auth::create_viewer),
        )
        .route("/api/v1/logs/operation", get(jobs::logs))
        .route(
            "/api/v1/schedules",
            get(schedules::list).post(schedules::change),
        )
        .route(
            "/api/v1/admin/transfer",
            axum::routing::post(hosting::transfer),
        )
        .route(
            "/api/v1/admin",
            axum::routing::post(hosting::admin)
                .layer(axum::extract::DefaultBodyLimit::max(
                    6 * 1024 * 1024 + 16384,
                ))
                .layer(axum::middleware::from_fn(hosting::limit_admin)),
        )
        .route(
            "/api/v1/vault/publish",
            axum::routing::post(archives::publish),
        )
        .route("/api/v1/vault", get(archives::list).post(archives::recover))
        .route("/api/v1/copies", axum::routing::post(hosting::copies))
        .route("/api/v1/services", axum::routing::post(hosting::services))
        .route("/api/v1/tasks", get(jobs::list))
        .route(
            "/api/v1/diagnostics/{name}",
            axum::routing::post(diagnostics::run),
        )
        .route("/api/v1/sites", get(sites::list).post(sites::publish))
        .route(
            "/api/v1/websites",
            get(hosting::list)
                .post(hosting::operate)
                .layer(axum::extract::DefaultBodyLimit::max(320 * 1024)),
        )
        .route(
            "/api/v1/sites/{name}",
            axum::routing::delete(sites::unpublish),
        )
        .route("/api/v1/docker/containers", get(docker::containers))
        .route(
            "/api/v1/data/{engine}/{name}/{action}",
            axum::routing::post(operations::transfer)
                .layer(axum::extract::DefaultBodyLimit::max(operations::MAX_DATA))
                .layer(axum::middleware::from_fn(operations::limit_transfer)),
        )
        .route(
            "/api/v1/operations",
            axum::routing::post(operations::operate),
        )
        .route(
            "/api/v1/databases/{name}/query",
            axum::routing::post(databases::query),
        )
        .route(
            "/api/v1/databases/{name}/restore",
            axum::routing::post(databases::restore),
        )
        .route(
            "/api/v1/databases",
            get(databases::list).post(databases::create),
        )
        .route(
            "/api/v1/databases/{name}/backup",
            axum::routing::post(databases::backup),
        )
        .route("/api/v1/files/batch", axum::routing::post(files::batch))
        .route("/api/v1/files/list", get(files::list))
        .route("/api/v1/files/chunk", axum::routing::post(files::chunk))
        .route(
            "/api/v1/databases/{name}/transfer",
            axum::routing::post(databases::transfer),
        )
        .route("/api/v1/files/upload", axum::routing::post(files::upload))
        .route("/api/v1/files/download", get(files::download))
        .route("/api/v1/files/operate", axum::routing::post(files::operate))
        .route("/api/v1/files/trash", get(files::trash))
        .route(
            "/api/v1/files/content",
            // JSON escaping can take six bytes per UTF-8 control byte.
            get(files::content)
                .put(files::save)
                .layer(axum::extract::DefaultBodyLimit::max(320 * 1024)),
        )
        .route("/api/v1/tasks/{id}", get(jobs::get))
        .route("/api/v1/tasks/{id}/retry", axum::routing::post(jobs::retry))
        .route(
            "/api/v1/settings/backup/create",
            axum::routing::post(jobs::backup),
        )
        .route_layer(axum::middleware::from_fn_with_state(
            db.clone(),
            auth::require_user,
        ));
    let app = Router::new()
        .route("/healthz", get(health))
        .with_state(rx)
        .route("/api/v1/auth/login", axum::routing::post(auth::login))
        .route("/api/v1/auth/restore", axum::routing::post(auth::restore))
        .merge(protected)
        .merge(web::routes())
        .with_state(db.clone())
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024))
        .layer(axum::middleware::map_response(
            |mut res: axum::response::Response| async move {
                res.headers_mut().insert(
                    axum::http::header::CACHE_CONTROL,
                    axum::http::HeaderValue::from_static("no-store"),
                );
                res
            },
        ));

    let port = std::env::var("ARMGUARD_PORT")
        .unwrap_or_else(|_| "18089".into())
        .parse::<u16>()
        .map_err(error::Error::internal)?;
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;

    let https_listener = match (
        std::env::var("ARMGUARD_HTTPS_PORT").ok(),
        std::env::var("ARMGUARD_TLS_CERT").ok(),
        std::env::var("ARMGUARD_TLS_KEY").ok(),
    ) {
        (Some(p), Some(cert), Some(key))
            if !p.is_empty() && !cert.is_empty() && !key.is_empty() =>
        {
            let https_port = p.parse::<u16>().map_err(error::Error::internal)?;
            Some(
                tls::TlsListener::bind(
                    https_port,
                    std::path::Path::new(&cert),
                    std::path::Path::new(&key),
                )
                .await?,
            )
        }
        _ => None,
    };

    let https_app = app
        .clone()
        .merge(
            Router::new()
                .route("/api/v1/terminal/ws", get(terminal::upgrade_https))
                .with_state(db.clone()),
        )
        .layer(axum::middleware::from_fn_with_state(
            entry::EntryGate::new(&db.root, true)?,
            entry::guard,
        ));
    let app = app.layer(axum::middleware::from_fn_with_state(
        entry::EntryGate::new(&db.root, false)?,
        entry::guard,
    ));

    let mut preview = sites::launch(&db.root).await?;
    let terminal = terminal::serve(db);
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let mut shutdown_https_rx = shutdown_tx.subscribe();
    let mut terminate = signal(SignalKind::terminate())?;
    tokio::spawn(async move {
        tokio::select! {
            _ = terminate.recv() => {},
            _ = tokio::signal::ctrl_c() => {},
        }
        let _ = shutdown_tx.send(true);
    });

    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<login_guard::Peer>(),
    )
    .with_graceful_shutdown(async move {
        let _ = shutdown_rx.wait_for(|v| *v).await;
    });
    let https_server = async move {
        match https_listener {
            Some(tls) => {
                axum::serve(
                    tls,
                    https_app.into_make_service_with_connect_info::<login_guard::Peer>(),
                )
                .with_graceful_shutdown(async move {
                    let _ = shutdown_https_rx.wait_for(|v| *v).await;
                })
                .await
            }
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        result = sample_loop(host, tx) => result,
        result = terminal => result,
        result = async { server.await } => result,
        result = https_server => result,
        status = async {
            match &mut preview {
                Some(child)=>child.wait().await,
                None=>std::future::pending().await,
            }
        } => Err(io::Error::other(format!("preview exited: {status:?}"))),
    }?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[tokio::test]
    async fn stale_readings_are_never_reported_as_healthy() {
        let mut sample = Host::read().unwrap().sample(None).unwrap();
        sample.taken = Instant::now() - Duration::from_secs(10);
        let (_tx, rx) = watch::channel(sample);
        assert_eq!(
            health(State(rx.clone())).await,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            realtime(State(rx)).await.unwrap_err().0,
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
}

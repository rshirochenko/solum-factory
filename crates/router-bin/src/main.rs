//! Weave Router binary — Axum serve + config / DB wiring.

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, Result};
use router_api::{app_router, AppState};
use router_config::Config;
use router_core::NoopInvalidationBus;
use tokio::net::TcpListener;
use tower_http::trace::TraceLayer;
use tracing::info;

#[tokio::main]
async fn main() -> Result<()> {
    router_telemetry::init_tracing().context("telemetry init")?;

    let config = Config::from_env().context("load config")?;
    run(config).await
}

async fn run(config: Config) -> Result<()> {
    // MVP: in-process no-op replaces GCP PubSub invalidation.
    let _invalidation = NoopInvalidationBus;

    let mut state = AppState::default();
    if let Some(database_url) = config.database_url.as_deref() {
        let pool = router_db::connect_and_migrate(database_url)
            .await
            .context("connect and migrate postgres")?;
        state.db = Some(Arc::new(pool));
        info!("postgres connected; migrations applied");
    } else {
        info!("DATABASE_URL unset; starting without postgres");
    }

    let addr = SocketAddr::from(([0, 0, 0, 0], config.port));
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("bind {addr}"))?;

    info!(
        %addr,
        service = %config.service_name,
        deployment_mode = config.deployment_mode.as_str(),
        strategy = %config.default_strategy,
        "router listening"
    );

    let app = app_router(state).layer(TraceLayer::new_for_http());

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("server error")?;

    info!("router shut down cleanly");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }

    info!("shutdown signal received");
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use http_body_util::BodyExt;
    use router_api::{app_router, AppState, HealthResponse, StartupResponse};
    use tower::ServiceExt;

    async fn body_bytes(response: axum::response::Response) -> Vec<u8> {
        response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .to_vec()
    }

    #[tokio::test]
    async fn healthz_returns_ok_json() {
        let response = app_router(AppState::default())
            .oneshot(
                Request::builder()
                    .uri("/healthz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body: HealthResponse =
            serde_json::from_slice(&body_bytes(response).await).expect("json");
        assert_eq!(body.status, "ok");
    }

    #[tokio::test]
    async fn livez_returns_ok_text() {
        let response = app_router(AppState::default())
            .oneshot(
                Request::builder()
                    .uri("/livez")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = String::from_utf8(body_bytes(response).await).expect("utf8");
        assert_eq!(body, "ok");
    }

    #[tokio::test]
    async fn startupz_reports_database_not_configured() {
        let response = app_router(AppState::default())
            .oneshot(
                Request::builder()
                    .uri("/startupz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body: StartupResponse =
            serde_json::from_slice(&body_bytes(response).await).expect("json");
        assert_eq!(body.status, "ok");
        assert_eq!(body.database, "not_configured");
    }

    #[tokio::test]
    async fn ping_routes_are_gone() {
        let response = app_router(AppState::default())
            .oneshot(
                Request::builder()
                    .uri("/api/ping")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
}

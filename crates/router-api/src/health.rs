use std::sync::Arc;
use std::time::Duration;

use axum::{extract::State, http::StatusCode, Json};
use serde::{Deserialize, Serialize};

/// Shared process state for health / startup probes.
#[derive(Clone, Default)]
pub struct AppState {
    /// Optional Postgres pool; when set, `/startupz` pings the database.
    pub db: Option<Arc<router_db::DbPool>>,
}

/// JSON body for `/healthz`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HealthResponse {
    pub status: String,
}

/// JSON body for `/startupz`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StartupResponse {
    pub status: String,
    pub database: String,
}

/// Plain-text body for `/livez`.
pub type LiveResponse = &'static str;

/// Process liveness probe — always 200 when the process can answer.
pub async fn livez() -> (StatusCode, LiveResponse) {
    (StatusCode::OK, "ok")
}

/// Process health probe — JSON status for operators and smoke tests.
pub async fn healthz() -> (StatusCode, Json<HealthResponse>) {
    (
        StatusCode::OK,
        Json(HealthResponse {
            status: "ok".to_string(),
        }),
    )
}

/// Startup probe — confirms init and optionally pings Postgres (2s budget).
pub async fn startupz(State(state): State<AppState>) -> (StatusCode, Json<StartupResponse>) {
    match &state.db {
        None => (
            StatusCode::OK,
            Json(StartupResponse {
                status: "ok".to_string(),
                database: "not_configured".to_string(),
            }),
        ),
        Some(pool) => {
            let ping = tokio::time::timeout(Duration::from_secs(2), router_db::ping(pool)).await;
            match ping {
                Ok(Ok(())) => (
                    StatusCode::OK,
                    Json(StartupResponse {
                        status: "ok".to_string(),
                        database: "ok".to_string(),
                    }),
                ),
                Ok(Err(err)) => (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(StartupResponse {
                        status: "degraded".to_string(),
                        database: format!("error: {err}"),
                    }),
                ),
                Err(_) => (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(StartupResponse {
                        status: "degraded".to_string(),
                        database: "error: ping timed out".to_string(),
                    }),
                ),
            }
        }
    }
}

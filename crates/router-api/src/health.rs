use std::sync::Arc;
use std::time::Duration;

use axum::{extract::State, http::StatusCode, Json};
use router_auth::HasAuthStore;
use router_db::DbAuthStore;
use serde::{Deserialize, Serialize};

/// Shared process state for health / auth / startup probes.
#[derive(Clone, Default)]
pub struct AppState {
    /// Optional Postgres-backed auth store; when set, `/startupz` pings the DB
    /// and bearer auth can resolve `rk_` keys.
    pub auth: Option<Arc<DbAuthStore>>,
}

impl AppState {
    /// Build state from an optional pool (wraps [`DbAuthStore`]).
    pub fn with_db(pool: Option<router_db::DbPool>) -> Self {
        Self {
            auth: pool.map(|p| Arc::new(DbAuthStore::new(p))),
        }
    }

    /// Borrow the underlying pool when configured.
    pub fn db(&self) -> Option<&router_db::DbPool> {
        self.auth.as_ref().map(|store| store.pool())
    }
}

impl HasAuthStore for AppState {
    type Store = DbAuthStore;

    fn auth_store(&self) -> Option<&Self::Store> {
        self.auth.as_deref()
    }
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
    match state.db() {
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

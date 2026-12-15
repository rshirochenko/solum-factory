use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use axum::{extract::State, http::StatusCode, Json};
use router_analytics::{AnalyticsEmitter, NoopEmitter};
use router_auth::{AuthStore, HasAuthStore};
use router_db::DbPool;
use router_providers::ProviderRegistry;
use router_telemetry::TelemetrySink;
use serde::{Deserialize, Serialize};

use crate::route::RouteServices;
use crate::sessions::HasTelemetrySink;

/// Shared process state for health / auth / routing / providers / telemetry.
#[derive(Clone)]
pub struct AppState {
    /// Optional auth store (`DbAuthStore` or `MemoryAuthStore`).
    pub auth: Option<Arc<dyn AuthStore>>,
    /// Optional Postgres pool for `/startupz` pings.
    pub db: Option<DbPool>,
    /// In-process routing strategies + catalog.
    pub routing: RouteServices,
    /// Upstream provider clients + API keys.
    pub providers: Arc<ProviderRegistry>,
    /// Optional telemetry sink (in-memory for smoke; Postgres when `db` is set).
    pub telemetry: Option<Arc<dyn TelemetrySink>>,
    /// PostHog product analytics (no-op when unset / disabled).
    pub analytics: Arc<dyn AnalyticsEmitter>,
    /// Installation / deployment providers excluded from selection (and
    /// Anthropic `count_tokens` upstream).
    pub excluded_providers: HashSet<String>,
    /// BYOK gateway provider ids present for the request/installation
    /// (`anthropic_gateway`, `openai_gateway`, …).
    pub gateway_providers: HashSet<String>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            auth: None,
            db: None,
            routing: RouteServices::default(),
            providers: Arc::new(ProviderRegistry::empty()),
            telemetry: None,
            analytics: Arc::new(NoopEmitter),
            excluded_providers: HashSet::new(),
            gateway_providers: HashSet::new(),
        }
    }
}

impl AppState {
    /// Build state from an optional pool (wraps [`router_db::DbAuthStore`]).
    pub fn with_db(pool: Option<DbPool>) -> Self {
        match pool {
            Some(pool) => Self {
                auth: Some(Arc::new(router_db::DbAuthStore::new(pool.clone()))),
                db: Some(pool),
                routing: RouteServices::default(),
                providers: Arc::new(ProviderRegistry::empty()),
                telemetry: None,
                analytics: Arc::new(NoopEmitter),
                excluded_providers: HashSet::new(),
                gateway_providers: HashSet::new(),
            },
            None => Self::default(),
        }
    }

    /// Borrow the underlying pool when configured.
    pub fn db(&self) -> Option<&DbPool> {
        self.db.as_ref()
    }
}

impl HasAuthStore for AppState {
    fn auth_store(&self) -> Option<&dyn AuthStore> {
        self.auth.as_deref()
    }
}

impl HasTelemetrySink for AppState {
    fn telemetry_sink(&self) -> Option<&dyn TelemetrySink> {
        self.telemetry.as_deref()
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

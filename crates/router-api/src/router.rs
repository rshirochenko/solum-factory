use axum::{routing::get, Router};

use crate::health::{healthz, livez, startupz, AppState};

/// Build the top-level Axum router with shared [`AppState`].
pub fn app_router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/livez", get(livez))
        .route("/startupz", get(startupz))
        .with_state(state)
}

/// Convenience router with empty state (no database).
pub fn app_router_without_db() -> Router {
    app_router(AppState::default())
}

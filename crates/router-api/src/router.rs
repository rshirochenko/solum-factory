use axum::{
    routing::{get, post},
    Router,
};

use crate::health::{healthz, livez, startupz, AppState};
use crate::inference::messages_stub;
use crate::sessions::sessions_router_for_app;
use crate::validate::validate;

/// Build the top-level Axum router with shared [`AppState`].
pub fn app_router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/livez", get(livez))
        .route("/startupz", get(startupz))
        .route("/validate", get(validate))
        .route("/v1/messages", post(messages_stub))
        .merge(sessions_router_for_app())
        .with_state(state)
}

/// Convenience router with empty state (no database).
pub fn app_router_without_db() -> Router {
    app_router(AppState::default())
}

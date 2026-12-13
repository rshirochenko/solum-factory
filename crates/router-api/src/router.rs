use axum::{
    routing::{get, post},
    Router,
};

use crate::health::{healthz, livez, startupz, AppState};
use crate::proxy::{chat_completions, messages};
use crate::responses::responses_router;
use crate::route::{list_strategies, route};
use crate::sessions::sessions_router_for_app;
use crate::validate::validate;

/// Build the top-level Axum router with shared [`AppState`].
pub fn app_router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/livez", get(livez))
        .route("/startupz", get(startupz))
        .route("/validate", get(validate))
        .route("/v1/messages", post(messages))
        .route("/v1/chat/completions", post(chat_completions))
        .route("/v1/route", post(route))
        .route("/v1/route/strategies", get(list_strategies))
        .merge(responses_router())
        .merge(sessions_router_for_app())
        .with_state(state)
}

/// Convenience router with empty state (no database).
pub fn app_router_without_db() -> Router {
    app_router(AppState::default())
}

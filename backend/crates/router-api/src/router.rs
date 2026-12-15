use axum::{
    routing::{get, post},
    Router,
};
use router_ui::AdminUiState;

use crate::count_tokens::count_tokens;
use crate::health::{healthz, livez, startupz, AppState};
use crate::models::{get_model, list_models};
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
        .route("/v1/messages/count_tokens", post(count_tokens))
        .route("/v1/models", get(list_models))
        .route("/v1/models/{model}", get(get_model))
        .route("/v1/chat/completions", post(chat_completions))
        .route("/v1/route", post(route))
        .route("/v1/route/strategies", get(list_strategies))
        .merge(responses_router())
        .merge(sessions_router_for_app())
        .with_state(state)
}

/// Full process router: inference/API surface plus self-hosted admin `/ui`.
pub fn app_router_with_admin(state: AppState, admin: AdminUiState) -> Router {
    app_router(state).merge(router_ui::admin_ui_router(admin))
}

/// Shared app builder used by `router-bin` and smoke tests.
pub fn build_app(state: AppState, admin: Option<AdminUiState>) -> Router {
    match admin {
        Some(admin) => app_router_with_admin(state, admin),
        None => app_router(state),
    }
}

/// Convenience router with empty state (no database).
pub fn app_router_without_db() -> Router {
    app_router(AppState::default())
}

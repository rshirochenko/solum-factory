//! `/admin/v1/*` JSON handlers.

mod auth;
mod byok;
mod distribution;
mod keys;
mod metrics;
mod status;

use axum::routing::{delete, get, post, put};
use axum::Router;

use crate::state::AdminUiState;

pub fn admin_api_router() -> Router<AdminUiState> {
    Router::new()
        .route("/admin/v1/auth/login", post(auth::login))
        .route("/admin/v1/auth/logout", post(auth::logout))
        .route("/admin/v1/auth/me", get(auth::me))
        .route("/admin/v1/status", get(status::status))
        .route("/admin/v1/metrics/usage", get(metrics::usage))
        .route(
            "/admin/v1/routing/distribution",
            get(distribution::routing_distribution_handler),
        )
        .route(
            "/admin/v1/keys",
            get(keys::list_keys).post(keys::create_key),
        )
        .route("/admin/v1/keys/{id}", delete(keys::revoke_key))
        .route("/admin/v1/byok", get(byok::list_byok))
        .route(
            "/admin/v1/byok/{provider}",
            put(byok::upsert_byok).delete(byok::delete_byok),
        )
}

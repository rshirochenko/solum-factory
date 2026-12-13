use axum::{routing::get, Router};

use crate::health::{healthz, livez};

/// Build the top-level Axum router (health-only for Issue 02).
pub fn app_router() -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/livez", get(livez))
}

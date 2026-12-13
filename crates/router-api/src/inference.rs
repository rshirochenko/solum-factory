//! Stub inference routes that enforce bearer auth (full proxy lands later).

use axum::http::StatusCode;
use axum::Json;
use router_auth::AuthContext;
use serde_json::{json, Value};

/// Auth-gated stub for `POST /v1/messages`.
///
/// Unauthenticated callers receive 401 from [`AuthContext`]. Authenticated
/// callers get 501 until the provider proxy issue lands.
pub async fn messages_stub(_auth: AuthContext) -> (StatusCode, Json<Value>) {
    (
        StatusCode::NOT_IMPLEMENTED,
        Json(json!({
            "error": "not_implemented",
            "message": "inference proxy lands in a later issue"
        })),
    )
}

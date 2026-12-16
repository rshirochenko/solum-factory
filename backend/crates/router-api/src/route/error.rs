//! HTTP errors for `/v1/route`.

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use router_core::RouteError;
use router_telemetry::{emit_request_completed, RequestLog};
use serde_json::json;

/// HTTP errors for `/v1/route`.
#[derive(Debug)]
pub enum RouteApiError {
    BadRequest(String),
    NoEligibleProvider,
    Unavailable(String),
}

impl From<RouteError> for RouteApiError {
    fn from(value: RouteError) -> Self {
        match value {
            RouteError::NoEligibleProvider | RouteError::AllowlistEmptiesPool => {
                Self::NoEligibleProvider
            }
            RouteError::Unavailable(msg) => Self::Unavailable(msg),
            RouteError::InvalidKnobs(msg) => Self::BadRequest(msg),
        }
    }
}

impl IntoResponse for RouteApiError {
    fn into_response(self) -> axum::response::Response {
        let (status, code, message) = match &self {
            Self::BadRequest(msg) => (StatusCode::BAD_REQUEST, "invalid_request", msg.clone()),
            Self::NoEligibleProvider => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "no_eligible_provider",
                "no eligible provider for request".into(),
            ),
            Self::Unavailable(msg) => (
                StatusCode::SERVICE_UNAVAILABLE,
                "routing_unavailable",
                msg.clone(),
            ),
        };
        let _ = emit_request_completed(&RequestLog::new(
            uuid::Uuid::new_v4().to_string(),
            "/v1/route",
            "",
            "",
            status.as_u16(),
            0,
            false,
            false,
        ));
        (status, Json(json!({ "error": code, "message": message }))).into_response()
    }
}

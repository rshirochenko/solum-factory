use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use thiserror::Error;

/// Authentication and authorization errors.
#[derive(Debug, Error)]
pub enum AuthError {
    #[error("unauthorized")]
    Unauthorized,

    #[error("admin password not configured")]
    AdminPasswordNotConfigured,

    #[error("admin session invalid")]
    AdminSessionInvalid,

    #[error("admin login rate limited")]
    AdminLoginRateLimited,

    #[error("encryption error: {0}")]
    Encryption(String),

    #[error("auth store unavailable")]
    StoreUnavailable,

    #[error("auth error: {0}")]
    Failed(String),
}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        let (status, code) = match &self {
            Self::Unauthorized | Self::AdminSessionInvalid => {
                (StatusCode::UNAUTHORIZED, "invalid_key")
            }
            Self::AdminLoginRateLimited => (StatusCode::TOO_MANY_REQUESTS, "too_many_attempts"),
            Self::AdminPasswordNotConfigured => {
                (StatusCode::SERVICE_UNAVAILABLE, "admin_login_disabled")
            }
            Self::StoreUnavailable => (StatusCode::SERVICE_UNAVAILABLE, "auth_unavailable"),
            Self::Encryption(_) | Self::Failed(_) => {
                (StatusCode::INTERNAL_SERVER_ERROR, "auth_error")
            }
        };
        (status, Json(json!({ "error": code }))).into_response()
    }
}

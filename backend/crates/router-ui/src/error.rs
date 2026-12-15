use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use thiserror::Error;

/// UI rendering / admin API errors.
#[derive(Debug, Error)]
pub enum UiError {
    #[error("unauthorized")]
    Unauthorized,

    #[error("invalid credentials")]
    InvalidCredentials,

    #[error("not found")]
    NotFound,

    #[error("bad request: {0}")]
    BadRequest(String),

    #[error("missing password")]
    MissingPassword,

    #[error("request too large")]
    RequestTooLarge,

    #[error("too many attempts")]
    TooManyAttempts,

    #[error("admin cross-origin rejected")]
    AdminCrossOriginRejected,

    #[error("service unavailable: {0}")]
    ServiceUnavailable(String),

    #[error("auth error: {0}")]
    Auth(#[from] router_auth::AuthError),

    #[error("store error: {0}")]
    Store(String),

    #[error("ui error: {0}")]
    Failed(String),
}

impl IntoResponse for UiError {
    fn into_response(self) -> Response {
        match self {
            Self::Auth(err) => match err {
                router_auth::AuthError::AdminLoginRateLimited => {
                    Self::TooManyAttempts.into_response()
                }
                router_auth::AuthError::AdminSessionInvalid => {
                    Self::InvalidCredentials.into_response()
                }
                other => other.into_response(),
            },
            other => {
                let (status, code) = match &other {
                    Self::Unauthorized => (StatusCode::UNAUTHORIZED, "unauthorized"),
                    Self::InvalidCredentials => (StatusCode::UNAUTHORIZED, "invalid_credentials"),
                    Self::NotFound => (StatusCode::NOT_FOUND, "not_found"),
                    Self::BadRequest(_) => (StatusCode::BAD_REQUEST, "bad_request"),
                    Self::MissingPassword => (StatusCode::BAD_REQUEST, "missing_password"),
                    Self::RequestTooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "request_too_large"),
                    Self::TooManyAttempts => (StatusCode::TOO_MANY_REQUESTS, "too_many_attempts"),
                    Self::AdminCrossOriginRejected => {
                        (StatusCode::FORBIDDEN, "admin_cross_origin_rejected")
                    }
                    Self::ServiceUnavailable(_) => {
                        (StatusCode::SERVICE_UNAVAILABLE, "service_unavailable")
                    }
                    Self::Store(_) | Self::Failed(_) => {
                        (StatusCode::INTERNAL_SERVER_ERROR, "ui_error")
                    }
                    Self::Auth(_) => unreachable!("matched above"),
                };
                let mut body = json!({ "error": code });
                if matches!(other, Self::TooManyAttempts) {
                    body["hint"] = json!("Wait a few minutes before trying again.");
                }
                if matches!(other, Self::AdminCrossOriginRejected) {
                    body["message"] =
                        json!("Admin changes must come from the dashboard's own origin.");
                }
                if let Self::ServiceUnavailable(msg) | Self::BadRequest(msg) = &other {
                    body["message"] = json!(msg);
                }
                (status, Json(body)).into_response()
            }
        }
    }
}

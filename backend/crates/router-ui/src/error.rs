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

    #[error("not found")]
    NotFound,

    #[error("bad request: {0}")]
    BadRequest(String),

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
            Self::Auth(err) => err.into_response(),
            other => {
                let (status, code) = match &other {
                    Self::Unauthorized => (StatusCode::UNAUTHORIZED, "unauthorized"),
                    Self::NotFound => (StatusCode::NOT_FOUND, "not_found"),
                    Self::BadRequest(_) => (StatusCode::BAD_REQUEST, "bad_request"),
                    Self::Store(_) | Self::Failed(_) => {
                        (StatusCode::INTERNAL_SERVER_ERROR, "ui_error")
                    }
                    Self::Auth(_) => unreachable!("matched above"),
                };
                let message = other.to_string();
                (status, Json(json!({ "error": code, "message": message }))).into_response()
            }
        }
    }
}

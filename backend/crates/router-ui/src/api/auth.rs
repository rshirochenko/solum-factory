use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::error::UiError;
use crate::session::{clear_session_cookie, require_admin, set_cookie_header, set_session_cookie};
use crate::state::AdminUiState;

#[derive(Debug, Deserialize)]
pub(crate) struct LoginRequest {
    pub password: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct MeResponse {
    pub subject: String,
    pub expires_at_unix: i64,
}

pub(crate) async fn login(
    State(state): State<AdminUiState>,
    Json(body): Json<LoginRequest>,
) -> Result<impl IntoResponse, UiError> {
    state
        .admin_auth
        .verify_password(&body.password)
        .map_err(|_| UiError::Unauthorized)?;

    let (token, expires_at) = state.admin_auth.issue_session()?;
    let cookie = set_session_cookie(&token, expires_at, state.cookie_secure);

    Ok((
        StatusCode::OK,
        [(header::SET_COOKIE, set_cookie_header(cookie))],
        Json(json!({
            "ok": true,
            "subject": "admin",
            "expires_at_unix": expires_at,
        })),
    ))
}

pub(crate) async fn logout(State(state): State<AdminUiState>) -> impl IntoResponse {
    let cookie = clear_session_cookie(state.cookie_secure);
    (
        StatusCode::OK,
        [(header::SET_COOKIE, set_cookie_header(cookie))],
        Json(json!({ "ok": true })),
    )
}

pub(crate) async fn me(
    State(state): State<AdminUiState>,
    headers: HeaderMap,
) -> Result<Json<MeResponse>, UiError> {
    let principal = require_admin(&state.admin_auth, &headers)?;
    Ok(Json(MeResponse {
        subject: principal.subject,
        expires_at_unix: principal.expires_at_unix,
    }))
}

use std::net::SocketAddr;

use axum::body::{to_bytes, Body};
use axum::extract::{ConnectInfo, FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{header, Request, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::error::UiError;
use crate::session::{clear_session_cookie, require_admin, set_cookie_header, set_session_cookie};
use crate::state::AdminUiState;

/// Cap on admin login JSON bodies (4 KiB), matching upstream.
pub(crate) const MAX_ADMIN_LOGIN_BODY_BYTES: usize = 4 << 10;

#[derive(Debug, Deserialize)]
pub(crate) struct LoginRequest {
    pub password: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct MeResponse {
    pub subject: String,
    pub expires_at_unix: i64,
}

/// Immediate TCP peer IP for login lockout (never `X-Forwarded-For`).
pub(crate) struct RemotePeerIp(pub String);

impl<S> FromRequestParts<S> for RemotePeerIp
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let ip = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(addr)| addr.ip().to_string())
            .unwrap_or_default();
        Ok(Self(ip))
    }
}

pub(crate) async fn login(
    State(state): State<AdminUiState>,
    peer: RemotePeerIp,
    request: Request<Body>,
) -> Result<impl IntoResponse, UiError> {
    let body = to_bytes(request.into_body(), MAX_ADMIN_LOGIN_BODY_BYTES)
        .await
        .map_err(|_| UiError::RequestTooLarge)?;

    let req: LoginRequest = serde_json::from_slice(&body).map_err(|_| UiError::MissingPassword)?;
    if req.password.is_empty() {
        return Err(UiError::MissingPassword);
    }

    state
        .admin_auth
        .verify_password_from_ip(&peer.0, &req.password)
        .map_err(|err| match err {
            router_auth::AuthError::AdminLoginRateLimited => UiError::TooManyAttempts,
            router_auth::AuthError::AdminSessionInvalid => UiError::InvalidCredentials,
            other => UiError::Auth(other),
        })?;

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
    headers: axum::http::HeaderMap,
) -> Result<Json<MeResponse>, UiError> {
    let principal = require_admin(&state.admin_auth, &headers)?;
    Ok(Json(MeResponse {
        subject: principal.subject,
        expires_at_unix: principal.expires_at_unix,
    }))
}

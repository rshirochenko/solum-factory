//! Admin session cookie helpers (HttpOnly, SameSite=Lax).

use axum::http::{header, HeaderMap, HeaderValue};
use router_auth::{AdminAuth, AdminPrincipal, ADMIN_SESSION_COOKIE_NAME};

use crate::error::UiError;

/// Extract the admin session cookie value from request headers.
pub fn session_token_from_headers(headers: &HeaderMap) -> Option<String> {
    let cookie = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in cookie.split(';') {
        let part = part.trim();
        let Some((name, value)) = part.split_once('=') else {
            continue;
        };
        if name == ADMIN_SESSION_COOKIE_NAME && !value.is_empty() {
            return Some(value.to_string());
        }
    }
    None
}

/// Verify the inbound admin session cookie (or return Unauthorized).
pub fn require_admin(auth: &AdminAuth, headers: &HeaderMap) -> Result<AdminPrincipal, UiError> {
    let token = session_token_from_headers(headers).ok_or(UiError::Unauthorized)?;
    auth.verify_session(&token)
        .map_err(|_| UiError::Unauthorized)
}

/// Build a `Set-Cookie` value for a new admin session.
pub fn set_session_cookie(token: &str, expires_at_unix: i64, secure: bool) -> String {
    let mut cookie = format!(
        "{ADMIN_SESSION_COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}",
        (expires_at_unix - now_unix()).max(0)
    );
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

/// Build a clearing `Set-Cookie` for logout.
pub fn clear_session_cookie(secure: bool) -> String {
    let mut cookie = format!(
        "{ADMIN_SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"
    );
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

pub fn set_cookie_header(value: String) -> HeaderValue {
    HeaderValue::from_str(&value).unwrap_or_else(|_| HeaderValue::from_static(""))
}

fn now_unix() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

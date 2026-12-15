//! Admin session cookie helpers (HttpOnly, SameSite=Lax) + CSRF guards.

use axum::http::{header, HeaderMap, HeaderValue, Method};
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

/// Admin-cookie auth for state-changing routes, plus cross-origin protection.
///
/// Mirrors upstream `WithAdminOnly` + `http.CrossOriginProtection`: safe methods
/// always pass the origin check; browser mutations with `Sec-Fetch-Site` other
/// than `same-origin`/`none`, or a mismatched/null `Origin`, are rejected with
/// `admin_cross_origin_rejected`.
pub fn require_admin_mutation(
    auth: &AdminAuth,
    method: &Method,
    headers: &HeaderMap,
) -> Result<AdminPrincipal, UiError> {
    let principal = require_admin(auth, headers)?;
    check_admin_cross_origin(method, headers)?;
    Ok(principal)
}

/// Reject cross-origin state-changing admin requests (CSRF).
pub fn check_admin_cross_origin(method: &Method, headers: &HeaderMap) -> Result<(), UiError> {
    if is_safe_method(method) {
        return Ok(());
    }

    match header_str(headers, "sec-fetch-site") {
        Some("same-origin") | Some("none") => return Ok(()),
        Some("") | None => {}
        Some(_) => return Err(UiError::AdminCrossOriginRejected),
    }

    let Some(origin) = header_str(headers, header::ORIGIN.as_str()) else {
        // Neither Sec-Fetch-Site nor Origin: same-origin or non-browser.
        return Ok(());
    };

    if origin.eq_ignore_ascii_case("null") {
        return Err(UiError::AdminCrossOriginRejected);
    }

    let host = header_str(headers, header::HOST.as_str()).unwrap_or("");
    if origin_host_matches(origin, host) {
        return Ok(());
    }

    Err(UiError::AdminCrossOriginRejected)
}

fn is_safe_method(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// Compare `Origin`'s host (scheme://host[:port]) to the request `Host` header.
fn origin_host_matches(origin: &str, host: &str) -> bool {
    let Some(rest) = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
    else {
        return false;
    };
    let origin_host = rest.split('/').next().unwrap_or(rest);
    !origin_host.is_empty() && origin_host.eq_ignore_ascii_case(host)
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
    let mut cookie =
        format!("{ADMIN_SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0");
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

#[cfg(test)]
mod cross_origin_tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in pairs {
            map.insert(
                axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        map
    }

    #[test]
    fn rejects_cross_site_and_mismatched_origin_mutations() {
        let cases: &[(&[(&str, &str)],)] = &[
            (&[("sec-fetch-site", "same-site")],),
            (&[("sec-fetch-site", "cross-site")],),
            (&[
                ("origin", "http://localhost:3000"),
                ("host", "localhost:8080"),
            ],),
            (&[
                ("origin", "http://docs.localhost:8080"),
                ("host", "localhost:8080"),
            ],),
            (&[("origin", "null"), ("host", "localhost:8080")],),
        ];
        for (pairs,) in cases {
            let h = headers(pairs);
            assert!(
                matches!(
                    check_admin_cross_origin(&Method::POST, &h),
                    Err(UiError::AdminCrossOriginRejected)
                ),
                "expected reject for {pairs:?}"
            );
        }
    }

    #[test]
    fn allows_same_origin_and_non_browser_mutations() {
        let cases: &[&[(&str, &str)]] = &[
            &[("sec-fetch-site", "same-origin")],
            &[
                ("sec-fetch-site", "same-origin"),
                ("origin", "http://localhost:5173"),
            ],
            &[
                ("origin", "http://localhost:8080"),
                ("host", "localhost:8080"),
            ],
            &[],
        ];
        for pairs in cases {
            let h = headers(pairs);
            assert!(
                check_admin_cross_origin(&Method::POST, &h).is_ok(),
                "expected allow for {pairs:?}"
            );
        }
    }

    #[test]
    fn allows_cross_site_reads() {
        let h = headers(&[("sec-fetch-site", "cross-site")]);
        assert!(check_admin_cross_origin(&Method::GET, &h).is_ok());
    }
}

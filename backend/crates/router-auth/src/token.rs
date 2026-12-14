//! Extract routing bearer tokens from inbound HTTP headers.

/// Header used when clients must preserve `Authorization` / `x-api-key` for upstream.
pub const ROUTER_KEY_HEADER: &str = "x-weave-router-key";

/// Resolve the routing token from request headers.
///
/// Order matches upstream Weave middleware:
/// 1. `X-Weave-Router-Key`
/// 2. `Authorization: Bearer …`
/// 3. `x-api-key`
/// 4. `x-goog-api-key`
pub fn routing_token_from_headers(headers: &http::HeaderMap) -> Option<String> {
    if let Some(token) = header_nonempty(headers, ROUTER_KEY_HEADER) {
        return Some(token);
    }
    if let Some(value) = headers
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        if let Some(token) = bearer_token(value) {
            return Some(token);
        }
    }
    if let Some(token) = header_nonempty(headers, "x-api-key") {
        return Some(token);
    }
    header_nonempty(headers, "x-goog-api-key")
}

/// Parse `Authorization: Bearer <token>` (case-insensitive scheme).
pub fn bearer_token(header: &str) -> Option<String> {
    let header = header.trim();
    let (scheme, rest) = header.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = rest.trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

fn header_nonempty(headers: &http::HeaderMap, name: &str) -> Option<String> {
    headers.get(name).and_then(|v| {
        let s = v.to_str().ok()?.trim();
        if s.is_empty() {
            None
        } else {
            Some(s.to_string())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::{HeaderMap, HeaderValue};

    #[test]
    fn prefers_router_key_header() {
        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::AUTHORIZATION,
            HeaderValue::from_static("Bearer rk_from_auth"),
        );
        headers.insert("x-api-key", HeaderValue::from_static("rk_from_x_api_key"));
        headers.insert(
            ROUTER_KEY_HEADER,
            HeaderValue::from_static("rk_from_router_key"),
        );
        assert_eq!(
            routing_token_from_headers(&headers).as_deref(),
            Some("rk_from_router_key")
        );
    }

    #[test]
    fn falls_back_to_bearer_then_x_api_key() {
        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::AUTHORIZATION,
            HeaderValue::from_static("Bearer rk_bearer"),
        );
        assert_eq!(
            routing_token_from_headers(&headers).as_deref(),
            Some("rk_bearer")
        );

        headers.clear();
        headers.insert("x-api-key", HeaderValue::from_static("rk_x"));
        assert_eq!(
            routing_token_from_headers(&headers).as_deref(),
            Some("rk_x")
        );
    }

    #[test]
    fn bearer_token_parse_is_case_insensitive_and_rejects_empty() {
        assert_eq!(bearer_token("Bearer rk_abc").as_deref(), Some("rk_abc"));
        assert_eq!(bearer_token("bearer rk_abc").as_deref(), Some("rk_abc"));
        assert_eq!(bearer_token("BEARER rk_abc").as_deref(), Some("rk_abc"));
        assert_eq!(bearer_token("Basic rk_abc"), None);
        assert_eq!(bearer_token("Bearer"), None);
        assert_eq!(bearer_token("Bearer   "), None);
        assert_eq!(bearer_token(""), None);
    }
}

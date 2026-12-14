//! HTTP header adapters for Codex / client model passthrough.

use axum::http::HeaderMap;
use router_core::resolve_force_model_id;

/// Header that opts a Codex install into client model passthrough.
pub const X_WEAVE_MODEL_PASSTHROUGH: &str = "x-weave-model-passthrough";

/// Header that loads the router Codex model catalog (also enables passthrough).
pub const X_WEAVE_CODEX_MODEL_CATALOG: &str = "x-weave-codex-model-catalog";

/// Client application identity header (`codex`, `claude-code`, …).
pub const X_APP: &str = "x-app";

fn header_is_one(headers: &HeaderMap, name: &str) -> bool {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim() == "1")
}

fn client_app(headers: &HeaderMap) -> Option<&str> {
    headers.get(X_APP).and_then(|v| v.to_str().ok())
}

/// Resolve the force-model id for an HTTP route/proxy body.
pub fn resolve_force_model(
    force_model: Option<&str>,
    model: Option<&str>,
    headers: &HeaderMap,
) -> Option<String> {
    resolve_force_model_id(
        force_model,
        model,
        client_app(headers),
        header_is_one(headers, X_WEAVE_MODEL_PASSTHROUGH),
        header_is_one(headers, X_WEAVE_CODEX_MODEL_CATALOG),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in pairs {
            map.insert(
                axum::http::HeaderName::from_bytes(k.as_bytes()).expect("header name"),
                HeaderValue::from_str(v).expect("header value"),
            );
        }
        map
    }

    #[test]
    fn passthrough_header_keeps_launched_codex_model() {
        let h = headers(&[(X_APP, "codex"), (X_WEAVE_MODEL_PASSTHROUGH, "1")]);
        assert_eq!(
            resolve_force_model(None, Some("gpt-4.1"), &h).as_deref(),
            Some("gpt-4.1")
        );
    }

    #[test]
    fn legacy_codex_without_headers_routes_named_model() {
        let h = headers(&[(X_APP, "codex")]);
        assert_eq!(resolve_force_model(None, Some("gpt-4.1"), &h), None);
    }

    #[test]
    fn non_codex_client_still_forces_named_model() {
        let h = headers(&[(X_APP, "claude-code")]);
        assert_eq!(
            resolve_force_model(None, Some("gpt-4.1"), &h).as_deref(),
            Some("gpt-4.1")
        );
    }
}

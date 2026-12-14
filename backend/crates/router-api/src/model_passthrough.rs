//! Client model passthrough helpers (upstream Codex / ingress selection).
//!
//! Codex clients that send a named launch model only force that model when
//! `X-Weave-Model-Passthrough: 1` or `X-Weave-Codex-Model-Catalog: 1` is set.
//! Automatic / routing models always continue to route.

use axum::http::HeaderMap;

/// Header that opts a Codex install into client model passthrough.
pub const X_WEAVE_MODEL_PASSTHROUGH: &str = "x-weave-model-passthrough";

/// Header that loads the router Codex model catalog (also enables passthrough).
pub const X_WEAVE_CODEX_MODEL_CATALOG: &str = "x-weave-codex-model-catalog";

/// Client application identity header (`codex`, `claude-code`, …).
pub const X_APP: &str = "x-app";

/// True when the request identifies as the Codex client app.
pub fn is_codex_client(headers: &HeaderMap) -> bool {
    headers
        .get(X_APP)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|app| app.eq_ignore_ascii_case("codex"))
}

/// Models that must keep routing even when passthrough headers are present.
pub fn is_automatic_routing_model(model: &str) -> bool {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "auto" | "weave-auto" | "router" | "router-auto"
    ) || lower.starts_with("codex-auto-")
        || lower.starts_with("gpt-daybreak-")
}

fn header_is_one(headers: &HeaderMap, name: &str) -> bool {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim() == "1")
}

/// Whether Codex (or preset) passthrough should honour the requested model.
///
/// Mirrors upstream `ApplyCodexModelPassthrough` + install-time
/// `X-Weave-Model-Passthrough` preset:
/// - non-Codex clients are unchanged by this helper (caller decides)
/// - automatic models clear passthrough
/// - catalog or model-passthrough header enables passthrough for named models
pub fn codex_model_passthrough_enabled(headers: &HeaderMap, requested_model: &str) -> bool {
    if !is_codex_client(headers) {
        return false;
    }
    if is_automatic_routing_model(requested_model) {
        return false;
    }
    header_is_one(headers, X_WEAVE_MODEL_PASSTHROUGH)
        || header_is_one(headers, X_WEAVE_CODEX_MODEL_CATALOG)
}

/// Resolve the force-model id for an HTTP route/proxy body.
///
/// - Explicit `force_model` always wins.
/// - Automatic routing models never force.
/// - Codex clients only force a named model when passthrough headers allow it.
/// - Other clients keep Solum MVP behaviour: a named `model` forces selection.
pub fn resolve_force_model(
    force_model: Option<&str>,
    model: Option<&str>,
    headers: &HeaderMap,
) -> Option<String> {
    if let Some(forced) = force_model.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(forced.to_string());
    }
    let requested = model.map(str::trim).filter(|s| !s.is_empty())?;
    if is_automatic_routing_model(requested) {
        return None;
    }
    if is_codex_client(headers) {
        if codex_model_passthrough_enabled(headers, requested) {
            return Some(requested.to_string());
        }
        return None;
    }
    Some(requested.to_string())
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
    fn catalog_header_passes_through_without_passthrough_header() {
        let h = headers(&[(X_APP, "codex"), (X_WEAVE_CODEX_MODEL_CATALOG, "1")]);
        assert_eq!(
            resolve_force_model(None, Some("gpt-4.1"), &h).as_deref(),
            Some("gpt-4.1")
        );
    }

    #[test]
    fn weave_auto_still_routes_with_catalog_header() {
        let h = headers(&[(X_APP, "codex"), (X_WEAVE_CODEX_MODEL_CATALOG, "1")]);
        assert_eq!(resolve_force_model(None, Some("weave-auto"), &h), None);
    }

    #[test]
    fn codex_auto_review_still_routes_with_passthrough() {
        let h = headers(&[(X_APP, "codex"), (X_WEAVE_MODEL_PASSTHROUGH, "1")]);
        assert_eq!(
            resolve_force_model(None, Some("codex-auto-review"), &h),
            None
        );
    }

    #[test]
    fn gpt_daybreak_still_routes_with_passthrough() {
        let h = headers(&[(X_APP, "codex"), (X_WEAVE_MODEL_PASSTHROUGH, "1")]);
        assert_eq!(
            resolve_force_model(None, Some("gpt-daybreak-blue-latest"), &h),
            None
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

    #[test]
    fn explicit_force_model_wins() {
        let h = headers(&[(X_APP, "codex")]);
        assert_eq!(
            resolve_force_model(Some("claude-haiku-4-5"), Some("gpt-4.1"), &h).as_deref(),
            Some("claude-haiku-4-5")
        );
    }
}

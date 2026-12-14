//! Client model passthrough helpers (Codex / ingress selection).

/// True when the model must keep routing even with passthrough headers.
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

/// Resolve force-model for an ingress body given client identity flags.
///
/// - Explicit `force_model` always wins.
/// - Automatic routing models never force.
/// - Codex clients only force a named model when `model_passthrough` or
///   `catalog_header` is set.
/// - Other clients keep Solum MVP behaviour: a named `model` forces selection.
pub fn resolve_force_model_id(
    force_model: Option<&str>,
    model: Option<&str>,
    client_app: Option<&str>,
    model_passthrough: bool,
    catalog_header: bool,
) -> Option<String> {
    if let Some(forced) = force_model.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(forced.to_string());
    }
    let requested = model.map(str::trim).filter(|s| !s.is_empty())?;
    if is_automatic_routing_model(requested) {
        return None;
    }
    let is_codex = client_app.is_some_and(|app| app.eq_ignore_ascii_case("codex"));
    if is_codex {
        if model_passthrough || catalog_header {
            return Some(requested.to_string());
        }
        return None;
    }
    Some(requested.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_without_headers_routes_named_model() {
        assert_eq!(
            resolve_force_model_id(None, Some("gpt-4.1"), Some("codex"), false, false),
            None
        );
    }

    #[test]
    fn codex_with_passthrough_forces_named_model() {
        assert_eq!(
            resolve_force_model_id(None, Some("gpt-4.1"), Some("codex"), true, false).as_deref(),
            Some("gpt-4.1")
        );
    }

    #[test]
    fn codex_auto_never_forces() {
        assert_eq!(
            resolve_force_model_id(None, Some("codex-auto-review"), Some("codex"), true, true),
            None
        );
    }

    #[test]
    fn non_codex_still_forces_named() {
        assert_eq!(
            resolve_force_model_id(None, Some("gpt-4.1"), Some("claude-code"), false, false)
                .as_deref(),
            Some("gpt-4.1")
        );
    }

    #[test]
    fn empty_force_model_falls_through_to_requested_model() {
        assert_eq!(
            resolve_force_model_id(Some(""), Some("gpt-4.1"), Some("claude-code"), false, false)
                .as_deref(),
            Some("gpt-4.1")
        );
        assert_eq!(
            resolve_force_model_id(
                Some("  "),
                Some("gpt-4.1"),
                Some("claude-code"),
                false,
                false
            )
            .as_deref(),
            Some("gpt-4.1")
        );
    }

    #[test]
    fn nonempty_force_model_still_wins() {
        assert_eq!(
            resolve_force_model_id(
                Some("claude-sonnet-4-5"),
                Some("gpt-4.1"),
                None,
                false,
                false
            )
            .as_deref(),
            Some("claude-sonnet-4-5")
        );
    }
}

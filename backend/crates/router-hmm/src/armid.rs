//! Roster arm ↔ catalog id helpers (Solum subset of upstream `armid`).

use router_core::Catalog;

/// Split an optional `:effort` suffix from a roster arm id.
pub fn split_effort(arm_id: &str) -> (&str, Option<&str>) {
    if let Some((base, effort)) = arm_id.rsplit_once(':') {
        if !base.is_empty() && is_valid_effort(effort) {
            return (base, Some(effort));
        }
    }
    (arm_id, None)
}

fn is_valid_effort(effort: &str) -> bool {
    matches!(
        effort,
        "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
    )
}

/// Resolve a roster arm id to a catalog model id.
///
/// Accepts bare Solum catalog ids (`gpt-4.1-nano`) and provider-prefixed
/// roster ids (`openai/gpt-4.1-nano`, `anthropic/claude-haiku-4.5`).
pub fn catalog_id_for_roster(catalog: &dyn Catalog, roster_id: &str) -> String {
    let (base, _) = split_effort(roster_id);
    if catalog.by_id(base).is_some() {
        return base.to_string();
    }

    let candidates = roster_id_candidates(base);
    for candidate in &candidates {
        if catalog.by_id(candidate).is_some() {
            return candidate.clone();
        }
    }

    // Fall back to the bare id after a provider prefix when the catalog is
    // missing the model (tests still assert on the projected share key).
    if let Some((_, rest)) = base.split_once('/') {
        let dashed = rest.replace('.', "-");
        if catalog.by_id(rest).is_some() {
            return rest.to_string();
        }
        if catalog.by_id(&dashed).is_some() {
            return dashed;
        }
        return dashed;
    }
    base.replace('.', "-")
}

fn roster_id_candidates(base: &str) -> Vec<String> {
    let mut out = Vec::new();
    out.push(base.replace('.', "-"));
    if let Some((_, rest)) = base.split_once('/') {
        out.push(rest.to_string());
        out.push(rest.replace('.', "-"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_core::StaticCatalog;

    #[test]
    fn split_effort_keeps_unknown_suffix() {
        assert_eq!(split_effort("gpt-4.1-nano"), ("gpt-4.1-nano", None));
        assert_eq!(
            split_effort("gpt-4.1-nano:high"),
            ("gpt-4.1-nano", Some("high"))
        );
        assert_eq!(
            split_effort("gpt-4.1-nano:not-effort"),
            ("gpt-4.1-nano:not-effort", None)
        );
    }

    #[test]
    fn catalog_id_resolves_provider_prefix_and_dots() {
        let catalog = StaticCatalog;
        assert_eq!(
            catalog_id_for_roster(&catalog, "openai/gpt-4.1-nano"),
            "gpt-4.1-nano"
        );
        assert_eq!(
            catalog_id_for_roster(&catalog, "anthropic/claude-haiku-4.5"),
            "claude-haiku-4-5"
        );
        assert_eq!(
            catalog_id_for_roster(&catalog, "claude-haiku-4-5"),
            "claude-haiku-4-5"
        );
        // Unknown dotted id falls back through candidate list (not empty / xyzzy).
        assert_eq!(
            catalog_id_for_roster(&catalog, "vendor/unknown.model"),
            "unknown-model"
        );
        assert_eq!(
            roster_id_candidates("vendor/claude-haiku-4.5"),
            vec![
                "vendor/claude-haiku-4-5".to_string(),
                "claude-haiku-4.5".to_string(),
                "claude-haiku-4-5".to_string(),
            ]
        );
    }
}

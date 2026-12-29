//! Force-model id aliases (upstream `routingpolicy/force_model_aliases.go`).
//!
//! Solum ships the delta aliases from upstream `eb256eef` plus a small set of
//! aliases that resolve onto models present in [`crate::StaticCatalog`].

use std::collections::HashMap;
use std::sync::OnceLock;

fn alias_table() -> &'static HashMap<&'static str, &'static str> {
    static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    TABLE.get_or_init(|| {
        HashMap::from([
            // Upstream eb256eef / #3276 — qwen3.8-flash aliases.
            ("qwen/qwen-3.8-flash", "qwen/qwen3.8-flash"),
            ("qwen-3.8-flash", "qwen/qwen3.8-flash"),
            // Existing qwen3.8-max family aliases that resolve onto catalog.
            ("qwen/qwen-3.8-max", "qwen/qwen3.8-max"),
            ("qwen-3.8-max", "qwen/qwen3.8-max"),
            ("qwen3.8-max", "qwen/qwen3.8-max"),
            ("qwen3.8", "qwen/qwen3.8-max"),
            ("qwen-3.8", "qwen/qwen3.8-max"),
            ("kimi-k3.1", "moonshotai/kimi-k3.1"),
            ("kimi-k3.1-pro", "moonshotai/kimi-k3.1"),
            // Upstream #3319 — tool-capable catalog expansion.
            (
                "deepseek-v4.1-flash-1214",
                "deepseek/deepseek-v4.1-flash-1214",
            ),
            ("qwen4-35b-a3b", "qwen/qwen4-35b-a3b"),
            ("qwen3.8-flash-next", "qwen/qwen3.8-flash-next"),
            ("glm-5.4", "z-ai/glm-5.4"),
            ("ling-3.2-air", "inclusionai/ling-3.2-air"),
            ("step-5", "stepfun/step-5"),
            ("muse-ember-1.1", "meta/muse-ember-1.1"),
        ])
    })
}

/// Resolve a force-model alias to its canonical catalog id.
///
/// Unknown ids are returned unchanged (trimmed). Empty input yields `None`.
pub fn resolve_force_model_alias(id: &str) -> Option<String> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(canonical) = alias_table().get(lower.as_str()) {
        return Some((*canonical).to_string());
    }
    Some(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Catalog, StaticCatalog};

    #[test]
    fn qwen_flash_aliases_resolve_to_roster_model() {
        for alias in ["qwen/qwen-3.8-flash", "qwen-3.8-flash", "Qwen-3.8-Flash"] {
            let resolved = resolve_force_model_alias(alias).expect("alias");
            assert_eq!(resolved, "qwen/qwen3.8-flash");
            assert!(
                StaticCatalog.by_id(&resolved).is_some(),
                "alias target must be catalogued"
            );
            assert!(
                !StaticCatalog
                    .by_id(&resolved)
                    .unwrap()
                    .capabilities
                    .force_model_only
            );
        }
    }

    #[test]
    fn empty_alias_is_none() {
        assert_eq!(resolve_force_model_alias(""), None);
        assert_eq!(resolve_force_model_alias("   "), None);
    }

    #[test]
    fn catalog_expansion_aliases_resolve() {
        let pairs = [
            (
                "deepseek-v4.1-flash-1214",
                "deepseek/deepseek-v4.1-flash-1214",
            ),
            ("qwen4-35b-a3b", "qwen/qwen4-35b-a3b"),
            ("qwen3.8-flash-next", "qwen/qwen3.8-flash-next"),
            ("glm-5.4", "z-ai/glm-5.4"),
            ("ling-3.2-air", "inclusionai/ling-3.2-air"),
            ("step-5", "stepfun/step-5"),
            ("muse-ember-1.1", "meta/muse-ember-1.1"),
        ];
        for (alias, canonical) in pairs {
            assert_eq!(
                resolve_force_model_alias(alias).as_deref(),
                Some(canonical),
                "alias {alias}"
            );
            assert!(
                StaticCatalog.by_id(canonical).is_some(),
                "canonical {canonical} must exist"
            );
        }
    }

    #[test]
    fn unknown_ids_pass_through() {
        assert_eq!(
            resolve_force_model_alias("claude-haiku-4-5").as_deref(),
            Some("claude-haiku-4-5")
        );
    }
}

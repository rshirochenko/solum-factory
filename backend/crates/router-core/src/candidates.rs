//! Candidate filtering: installation allow/deny, global exclusions, capabilities.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, Model};
use crate::session_pin::SessionPin;

/// Hard / soft exclusion sets after serving-side filtering.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Candidates {
    /// Positive eligible model ids (post-filter), in catalog order.
    pub models: Vec<String>,
    /// Hard denylist (installation excluded + derived allowlist gaps).
    pub excluded_models: HashSet<String>,
    /// Optional positive allowlist (`None` = unrestricted).
    pub allowed_models: Option<HashSet<String>>,
    /// Soft automatic-routing denylist (global exclusions, demotions).
    pub automatic_excluded_models: HashSet<String>,
    /// Preferred upstream provider for binding selection.
    pub preferred_provider: Option<String>,
}

/// Inputs used to build a [`Candidates`] set from a catalog.
#[derive(Debug, Clone, Default)]
pub struct FilterRequest {
    pub installation_allowed_models: Vec<String>,
    pub installation_excluded_models: Vec<String>,
    pub global_exclusions: Vec<String>,
    pub preferred_provider: Option<String>,
    pub require_images: bool,
    pub require_tools: bool,
    pub enabled_providers: Option<HashSet<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateViolation {
    AllowedModels,
    ExcludedModels,
    AutomaticExcludedModels,
    Capability,
    Provider,
}

impl Candidates {
    /// True when `model` fails a hard filter (allowlist / excluded).
    pub fn hard_filter_violation(&self, model: &str) -> Option<CandidateViolation> {
        if let Some(allowed) = &self.allowed_models {
            if !allowed.contains(model) {
                return Some(CandidateViolation::AllowedModels);
            }
        }
        if self.excluded_models.contains(model) {
            return Some(CandidateViolation::ExcludedModels);
        }
        None
    }

    pub fn automatically_excludes(&self, model: &str) -> bool {
        self.automatic_excluded_models.contains(model)
    }

    /// Whether an automatic session pin may continue serving `pin.model`.
    pub fn automatic_pin_eligible(
        &self,
        pin: &SessionPin,
        enabled_providers: Option<&HashSet<String>>,
    ) -> bool {
        pin_eligible(pin, self, enabled_providers)
            && !self.automatically_excludes(pin.model.as_str())
    }
}

/// Build eligible candidates from catalog + installation / deployment filters.
pub fn filter_candidates(catalog: &dyn Catalog, req: &FilterRequest) -> Candidates {
    let allowed = nonempty_set(&req.installation_allowed_models);
    let mut excluded: HashSet<String> = req.installation_excluded_models.iter().cloned().collect();
    let automatic: HashSet<String> = req.global_exclusions.iter().cloned().collect();

    if let Some(allowed) = &allowed {
        for model in catalog.models() {
            if !allowed.contains(&model.id) {
                excluded.insert(model.id.clone());
            }
        }
    }

    let preferred = req
        .preferred_provider
        .as_deref()
        .filter(|p| !p.is_empty())
        .map(str::to_string);

    let mut models = Vec::new();
    for model in catalog.models() {
        if model.capabilities.force_model_only {
            continue;
        }
        if model_ineligible(model, &excluded, &allowed, req).is_some() {
            continue;
        }
        if automatic.contains(&model.id) {
            continue;
        }
        models.push(model.id.clone());
    }

    if let Some(preferred_provider) = preferred.as_deref() {
        models.sort_by_key(|id| {
            let has_preferred = catalog
                .by_id(id)
                .map(|m| {
                    m.providers
                        .iter()
                        .any(|b| b.provider == preferred_provider && !b.force_model_only)
                })
                .unwrap_or(false);
            if has_preferred {
                0
            } else {
                1
            }
        });
    }

    Candidates {
        models,
        excluded_models: excluded,
        allowed_models: allowed,
        automatic_excluded_models: automatic,
        preferred_provider: preferred,
    }
}

fn nonempty_set(values: &[String]) -> Option<HashSet<String>> {
    if values.is_empty() {
        None
    } else {
        Some(values.iter().cloned().collect())
    }
}

fn model_ineligible(
    model: &Model,
    excluded: &HashSet<String>,
    allowed: &Option<HashSet<String>>,
    req: &FilterRequest,
) -> Option<CandidateViolation> {
    if let Some(allowed) = allowed {
        if !allowed.contains(&model.id) {
            return Some(CandidateViolation::AllowedModels);
        }
    }
    if excluded.contains(&model.id) {
        return Some(CandidateViolation::ExcludedModels);
    }
    if req.require_images && !model.capabilities.supports_images {
        return Some(CandidateViolation::Capability);
    }
    if req.require_tools && !model.capabilities.supports_tools {
        return Some(CandidateViolation::Capability);
    }
    if let Some(enabled) = &req.enabled_providers {
        let ok = model.providers.iter().any(|b| {
            !b.force_model_only
                && !b.subscription_overflow_only
                && enabled.contains(b.provider.as_str())
        });
        if !ok {
            return Some(CandidateViolation::Provider);
        }
    }
    None
}

fn pin_eligible(
    pin: &SessionPin,
    candidates: &Candidates,
    enabled_providers: Option<&HashSet<String>>,
) -> bool {
    if pin.model.is_empty() || pin.provider.is_empty() {
        return false;
    }
    if candidates
        .hard_filter_violation(pin.model.as_str())
        .is_some()
    {
        return false;
    }
    if let Some(enabled) = enabled_providers {
        if !enabled.contains(pin.provider.as_str()) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::StaticCatalog;
    use crate::session_pin::SessionPin;
    use chrono::Utc;
    use uuid::Uuid;

    fn pin(model: &str, provider: &str) -> SessionPin {
        SessionPin {
            session_key: [1u8; 16],
            role: SessionPin::DEFAULT_ROLE.into(),
            installation_id: Uuid::nil(),
            provider: provider.into(),
            model: model.into(),
            effort: String::new(),
            reason: "test".into(),
            strategy: "stub".into(),
            policy_group: String::new(),
            turn_count: 1,
            pinned_until: Utc::now() + chrono::Duration::hours(1),
            first_pinned_at: Utc::now(),
            last_seen_at: Utc::now(),
            last_input_tokens: 0,
            last_output_tokens: 0,
            last_served_model: model.into(),
            has_ever_switched: false,
            paired_provider: crate::ids::ProviderId::default(),
            paired_model: crate::ids::ModelId::default(),
        }
    }

    #[test]
    fn installation_exclusions_remove_models() {
        let catalog = StaticCatalog;
        let candidates = filter_candidates(
            &catalog,
            &FilterRequest {
                installation_excluded_models: vec!["claude-opus-4-6".into()],
                ..FilterRequest::default()
            },
        );
        assert!(!candidates.models.iter().any(|m| m == "claude-opus-4-6"));
        assert!(candidates.excluded_models.contains("claude-opus-4-6"));
        assert!(candidates.models.iter().any(|m| m == "claude-sonnet-4-5"));
    }

    #[test]
    fn allowlist_restricts_universe() {
        let catalog = StaticCatalog;
        let candidates = filter_candidates(
            &catalog,
            &FilterRequest {
                installation_allowed_models: vec!["gpt-4.1-mini".into(), "gpt-5-mini".into()],
                ..FilterRequest::default()
            },
        );
        assert_eq!(
            candidates.models,
            vec!["gpt-4.1-mini".to_string(), "gpt-5-mini".to_string()]
        );
        assert!(
            candidates.hard_filter_violation("claude-haiku-4-5")
                == Some(CandidateViolation::AllowedModels)
        );
    }

    #[test]
    fn global_exclusions_are_soft_automatic() {
        let catalog = StaticCatalog;
        let candidates = filter_candidates(
            &catalog,
            &FilterRequest {
                global_exclusions: vec!["gpt-4o".into()],
                ..FilterRequest::default()
            },
        );
        assert!(!candidates.models.iter().any(|m| m == "gpt-4o"));
        assert!(candidates.automatically_excludes("gpt-4o"));
        assert!(candidates.hard_filter_violation("gpt-4o").is_none());
    }

    #[test]
    fn preferred_provider_sorts_matching_models_first() {
        let catalog = StaticCatalog;
        let candidates = filter_candidates(
            &catalog,
            &FilterRequest {
                preferred_provider: Some("openai".into()),
                ..FilterRequest::default()
            },
        );
        let first = candidates.models.first().expect("non-empty");
        assert!(
            first.starts_with("gpt-"),
            "expected openai model first, got {first}"
        );
        assert_eq!(candidates.preferred_provider.as_deref(), Some("openai"));
    }

    #[test]
    fn pin_eligibility_respects_exclusions_and_allowlist() {
        let catalog = StaticCatalog;
        let open = filter_candidates(&catalog, &FilterRequest::default());
        assert!(open.automatic_pin_eligible(&pin("claude-haiku-4-5", "anthropic"), None));

        let excluded = filter_candidates(
            &catalog,
            &FilterRequest {
                installation_excluded_models: vec!["claude-haiku-4-5".into()],
                ..FilterRequest::default()
            },
        );
        assert!(!excluded.automatic_pin_eligible(&pin("claude-haiku-4-5", "anthropic"), None));

        let allowlisted = filter_candidates(
            &catalog,
            &FilterRequest {
                installation_allowed_models: vec!["gpt-4.1-mini".into()],
                ..FilterRequest::default()
            },
        );
        assert!(!allowlisted.automatic_pin_eligible(&pin("claude-haiku-4-5", "anthropic"), None));
        assert!(allowlisted.automatic_pin_eligible(&pin("gpt-4.1-mini", "openai"), None));

        let global = filter_candidates(
            &catalog,
            &FilterRequest {
                global_exclusions: vec!["gpt-4.1-mini".into()],
                ..FilterRequest::default()
            },
        );
        assert!(!global.automatic_pin_eligible(&pin("gpt-4.1-mini", "openai"), None));
    }

    #[test]
    fn capability_filter_requires_tools_and_images() {
        let catalog = StaticCatalog;
        let with_images = filter_candidates(
            &catalog,
            &FilterRequest {
                require_images: true,
                require_tools: true,
                ..FilterRequest::default()
            },
        );
        assert!(!with_images.models.is_empty());
        for id in &with_images.models {
            let model = catalog.by_id(id).unwrap();
            assert!(model.capabilities.supports_images);
            assert!(model.capabilities.supports_tools);
        }
    }

    /// Catalog with one routable binding and two non-routable-only models.
    struct ProviderFilterCatalog;

    impl Catalog for ProviderFilterCatalog {
        fn models(&self) -> &[Model] {
            use crate::catalog::{Capabilities, Pricing, ProviderBinding, Source, Tier};
            use std::sync::OnceLock;
            static MODELS: OnceLock<Vec<Model>> = OnceLock::new();
            MODELS
                .get_or_init(|| {
                    let caps = Capabilities {
                        supports_images: true,
                        supports_tools: true,
                        requires_signed_tool_history: false,
                        force_model_only: false,
                    };
                    let price = Pricing::new(1.0, 1.0);
                    vec![
                        Model {
                            id: "routable".into(),
                            source: Source::ClosedSource,
                            tier: Tier::Low,
                            context_window: 8_000,
                            max_output_tokens: None,
                            capabilities: caps,
                            providers: vec![ProviderBinding::primary("anthropic", price)],
                        },
                        Model {
                            id: "force-only".into(),
                            source: Source::ClosedSource,
                            tier: Tier::Low,
                            context_window: 8_000,
                            max_output_tokens: None,
                            capabilities: caps,
                            providers: vec![ProviderBinding {
                                force_model_only: true,
                                ..ProviderBinding::primary("anthropic", price)
                            }],
                        },
                        Model {
                            id: "overflow-only".into(),
                            source: Source::ClosedSource,
                            tier: Tier::Low,
                            context_window: 8_000,
                            max_output_tokens: None,
                            capabilities: caps,
                            providers: vec![ProviderBinding {
                                subscription_overflow_only: true,
                                ..ProviderBinding::primary("anthropic", price)
                            }],
                        },
                    ]
                })
                .as_slice()
        }
    }

    #[test]
    fn enabled_providers_require_routable_binding() {
        let catalog = ProviderFilterCatalog;
        let enabled = HashSet::from(["anthropic".to_string()]);
        let candidates = filter_candidates(
            &catalog,
            &FilterRequest {
                enabled_providers: Some(enabled),
                ..FilterRequest::default()
            },
        );
        assert_eq!(candidates.models, vec!["routable".to_string()]);
        assert!(!candidates.models.iter().any(|m| m == "force-only"));
        assert!(!candidates.models.iter().any(|m| m == "overflow-only"));
    }

    #[test]
    fn enabled_providers_drop_models_without_matching_provider() {
        let catalog = ProviderFilterCatalog;
        let enabled = HashSet::from(["openai".to_string()]);
        let candidates = filter_candidates(
            &catalog,
            &FilterRequest {
                enabled_providers: Some(enabled),
                ..FilterRequest::default()
            },
        );
        assert!(candidates.models.is_empty());
    }

    #[test]
    fn pin_rejects_empty_model_or_provider() {
        let catalog = StaticCatalog;
        let open = filter_candidates(&catalog, &FilterRequest::default());
        assert!(!open.automatic_pin_eligible(&pin("", "anthropic"), None));
        assert!(!open.automatic_pin_eligible(&pin("claude-haiku-4-5", ""), None));
    }

    #[test]
    fn pin_eligibility_respects_enabled_providers() {
        let catalog = StaticCatalog;
        let open = filter_candidates(&catalog, &FilterRequest::default());
        let enabled = HashSet::from(["anthropic".to_string()]);
        assert!(open.automatic_pin_eligible(&pin("claude-haiku-4-5", "anthropic"), Some(&enabled)));
        assert!(!open.automatic_pin_eligible(&pin("claude-haiku-4-5", "openai"), Some(&enabled)));
    }
}

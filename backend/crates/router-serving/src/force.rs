//! User `force_model` resolution (turn-loop precedence step 1).

use router_core::{resolve_force_model_alias, Catalog, Decision, RoutingMetadata};

use crate::error::ServingError;
use crate::types::TurnRequest;

/// Honour `force_model` when present and eligible.
///
/// Hard exclusions / unknown ids / missing capabilities fail closed with an
/// explicit [`ServingError`]. Automatic (soft) exclusions do **not** block a
/// user force — matching `docs/PROXY_TURN_LOOP.md`.
///
/// Force-model aliases (e.g. `qwen-3.8-flash` → `qwen/qwen3.8-flash`) are
/// resolved before catalog lookup (upstream `force_model_aliases.go`).
pub fn resolve_force_model(
    catalog: &dyn Catalog,
    turn: &TurnRequest,
) -> Result<Option<Decision>, ServingError> {
    let Some(raw_model_id) = turn.force_model() else {
        return Ok(None);
    };
    let Some(resolved) = resolve_force_model_alias(raw_model_id) else {
        return Ok(None);
    };
    let model_id = resolved.as_str();

    if turn
        .request
        .candidates
        .hard_filter_violation(model_id)
        .is_some()
        // Also reject when the raw alias was hard-excluded but the canonical id was not.
        || turn
            .request
            .candidates
            .hard_filter_violation(raw_model_id)
            .is_some()
    {
        return Err(ServingError::ForceModelExcluded {
            model: model_id.to_string(),
        });
    }

    let Some(model) = catalog.by_id(model_id) else {
        return Err(ServingError::ForceModelUnknown {
            model: model_id.to_string(),
        });
    };

    if turn.request.has_images && !model.capabilities.supports_images {
        return Err(ServingError::ForceModelIncapable {
            model: model_id.to_string(),
            reason: "images".into(),
        });
    }
    if turn.request.has_tools && !model.capabilities.supports_tools {
        return Err(ServingError::ForceModelIncapable {
            model: model_id.to_string(),
            reason: "tools".into(),
        });
    }

    let preferred = turn.request.preferred_provider.as_deref().or(turn
        .request
        .candidates
        .preferred_provider
        .as_deref());

    let Some(binding) = model.binding_preferring(preferred) else {
        return Err(ServingError::ForceModelExcluded {
            model: model_id.to_string(),
        });
    };

    if let Some(enabled) = &turn.enabled_providers {
        if !enabled.contains(binding.provider.as_str()) {
            return Err(ServingError::ForceModelExcluded {
                model: model_id.to_string(),
            });
        }
    }

    Ok(Some(Decision {
        provider: binding.provider.clone(),
        model: model.id.clone().into(),
        effort: String::new(),
        reason: "force_model".into(),
        metadata: Some(RoutingMetadata {
            strategy: Some("force_model".into()),
            policy_group: None,
            paired_model: None,
            paired_provider: None,
            candidate_models: turn.request.candidates.models.clone(),
            classifier_predicted_label: None,
            classifier_probabilities: None,
            escalation: None,
        }),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_core::{
        Candidates, Capabilities, Catalog, Model, Pricing, ProviderBinding, Request, Source,
        StaticCatalog,
    };
    use std::collections::HashSet;

    fn force_turn(model_id: &str) -> TurnRequest {
        TurnRequest::new(Request {
            force_model: Some(model_id.into()),
            candidates: Candidates {
                models: vec![model_id.into()],
                ..Candidates::default()
            },
            ..Request::default()
        })
    }

    #[test]
    fn force_honours_eligible_static_model() {
        let turn = force_turn("gpt-4.1-mini");
        let decision = resolve_force_model(&StaticCatalog, &turn)
            .unwrap()
            .expect("forced");
        assert_eq!(decision.model, "gpt-4.1-mini");
        assert_eq!(decision.provider, "openai");
        assert_eq!(decision.reason, "force_model");
    }

    #[test]
    fn force_resolves_qwen_flash_alias_onto_roster_model() {
        let turn = force_turn("qwen-3.8-flash");
        let decision = resolve_force_model(&StaticCatalog, &turn)
            .unwrap()
            .expect("forced");
        assert_eq!(decision.model, "qwen/qwen3.8-flash");
        assert_eq!(decision.provider, "deepinfra");
        assert_eq!(decision.reason, "force_model");
        assert!(
            !StaticCatalog
                .by_id("qwen/qwen3.8-flash")
                .unwrap()
                .capabilities
                .force_model_only
        );
    }

    #[test]
    fn force_rejects_when_raw_alias_is_hard_excluded() {
        // Canonical id is fine; only the raw alias is hard-excluded. The `||`
        // check must still refuse (kills `||` → `&&`).
        use router_core::Candidates;
        use std::collections::HashSet;

        let mut turn = force_turn("qwen-3.8-flash");
        turn.request.candidates = Candidates {
            models: vec!["qwen-3.8-flash".into(), "qwen/qwen3.8-flash".into()],
            excluded_models: HashSet::from(["qwen-3.8-flash".into()]),
            ..Candidates::default()
        };
        let err = resolve_force_model(&StaticCatalog, &turn).unwrap_err();
        assert!(matches!(err, ServingError::ForceModelExcluded { .. }));
    }

    #[test]
    fn force_prefers_concentrate_when_requested() {
        let mut turn = force_turn("qwen/qwen3.8-flash");
        turn.request.preferred_provider = Some("concentrate".into());
        let decision = resolve_force_model(&StaticCatalog, &turn)
            .unwrap()
            .expect("forced");
        assert_eq!(decision.provider, "concentrate");
        assert_eq!(decision.model, "qwen/qwen3.8-flash");
    }

    #[test]
    fn force_rejects_when_provider_disabled() {
        let mut turn = force_turn("claude-haiku-4-5");
        turn.enabled_providers = Some(HashSet::from(["openai".to_string()]));
        let err = resolve_force_model(&StaticCatalog, &turn).unwrap_err();
        assert!(matches!(err, ServingError::ForceModelExcluded { .. }));
    }

    #[test]
    fn force_rejects_missing_image_or_tool_capability() {
        let model = Model {
            id: "no-caps".into(),
            source: Source::ClosedSource,
            tier: router_core::Tier::Low,
            context_window: 8_000,
            max_output_tokens: None,
            capabilities: Capabilities {
                supports_images: false,
                supports_tools: false,
                ..Capabilities::default()
            },
            providers: vec![ProviderBinding::primary("openai", Pricing::new(0.1, 0.2))],
        };
        let catalog = FixedCatalog(vec![model]);

        let mut images = force_turn("no-caps");
        images.request.has_images = true;
        assert!(matches!(
            resolve_force_model(&catalog, &images),
            Err(ServingError::ForceModelIncapable { reason, .. }) if reason == "images"
        ));

        let mut tools = force_turn("no-caps");
        tools.request.has_tools = true;
        assert!(matches!(
            resolve_force_model(&catalog, &tools),
            Err(ServingError::ForceModelIncapable { reason, .. }) if reason == "tools"
        ));
    }

    #[test]
    fn force_succeeds_when_request_does_not_need_missing_caps() {
        // has_tools=false / has_images=false must not fail just because the model
        // lacks those caps (kills `has_tools && !supports` → `||`).
        let model = Model {
            id: "no-caps".into(),
            source: Source::ClosedSource,
            tier: router_core::Tier::Low,
            context_window: 8_000,
            max_output_tokens: None,
            capabilities: Capabilities {
                supports_images: false,
                supports_tools: false,
                ..Capabilities::default()
            },
            providers: vec![ProviderBinding::primary("openai", Pricing::new(0.1, 0.2))],
        };
        let catalog = FixedCatalog(vec![model]);
        let turn = force_turn("no-caps");
        assert!(!turn.request.has_tools);
        assert!(!turn.request.has_images);
        let decision = resolve_force_model(&catalog, &turn)
            .expect("force must succeed without tool/image demand")
            .expect("forced");
        assert_eq!(decision.model, "no-caps");
        assert_eq!(decision.provider, "openai");
        assert_eq!(decision.reason, "force_model");
    }

    struct FixedCatalog(Vec<Model>);

    impl Catalog for FixedCatalog {
        fn models(&self) -> &[Model] {
            &self.0
        }
    }
}

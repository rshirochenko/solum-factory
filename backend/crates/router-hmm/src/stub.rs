//! In-process stub strategy: always pick the configured baseline model.
//!
//! Makes zero upstream LLM calls. Classifier sidecars are not involved —
//! this is a pure catalog lookup over already-filtered candidates.

use async_trait::async_trait;
use router_core::{
    Catalog, Decision, Request, RouteCtx, RouteError, RoutingMetadata, Strategy, Tier,
};

/// Default baseline model id used when config does not override it.
pub const DEFAULT_BASELINE_MODEL: &str = "claude-haiku-4-5";

/// Strategy that always selects the configured baseline (or force_model).
///
/// Eligible-candidate filtering is the caller's responsibility (serving layer).
#[derive(Debug, Clone)]
pub struct StubStrategy {
    baseline_model: String,
}

impl Default for StubStrategy {
    fn default() -> Self {
        Self::new(DEFAULT_BASELINE_MODEL)
    }
}

impl StubStrategy {
    pub fn new(baseline_model: impl Into<String>) -> Self {
        Self {
            baseline_model: baseline_model.into(),
        }
    }

    pub fn baseline_model(&self) -> &str {
        &self.baseline_model
    }
}

#[async_trait]
impl Strategy for StubStrategy {
    async fn route(&self, ctx: &RouteCtx, req: Request) -> Result<Decision, RouteError> {
        if let Some(decision) = force_model_decision(&req, ctx.catalog.as_ref())? {
            return Ok(decision);
        }
        pick_baseline(ctx.catalog.as_ref(), &req, &self.baseline_model)
    }
}

fn force_model_decision(
    req: &Request,
    catalog: &dyn Catalog,
) -> Result<Option<Decision>, RouteError> {
    let Some(model_id) = req.force_model.as_deref().filter(|m| !m.is_empty()) else {
        return Ok(None);
    };
    if req.candidates.hard_filter_violation(model_id).is_some() {
        return Err(RouteError::NoEligibleProvider);
    }
    let Some(model) = catalog.by_id(model_id) else {
        return Err(RouteError::NoEligibleProvider);
    };
    let preferred = req
        .preferred_provider
        .as_deref()
        .or(req.candidates.preferred_provider.as_deref());
    let Some(binding) = model.binding_preferring(preferred) else {
        return Err(RouteError::NoEligibleProvider);
    };
    Ok(Some(Decision {
        provider: binding.provider.clone(),
        model: model.id.clone().into(),
        effort: String::new(),
        reason: "force_model".into(),
        metadata: Some(RoutingMetadata {
            strategy: Some("stub".into()),
            policy_group: None,
            paired_model: None,
            paired_provider: None,
            candidate_models: req.candidates.models.clone(),
            classifier_predicted_label: None,
            classifier_probabilities: None,
            escalation: None,
        }),
    }))
}

fn pick_baseline(
    catalog: &dyn Catalog,
    req: &Request,
    baseline_model: &str,
) -> Result<Decision, RouteError> {
    let preferred = req
        .preferred_provider
        .as_deref()
        .or(req.candidates.preferred_provider.as_deref());

    if eligible(req, baseline_model) {
        if let Some(model) = catalog.by_id(baseline_model) {
            if let Some(binding) = model.binding_preferring(preferred) {
                return Ok(Decision {
                    provider: binding.provider.clone(),
                    model: model.id.clone().into(),
                    effort: "low".into(),
                    reason: "stub:baseline".into(),
                    metadata: Some(RoutingMetadata {
                        strategy: Some("stub".into()),
                        policy_group: Some("baseline".into()),
                        paired_model: None,
                        paired_provider: None,
                        candidate_models: req.candidates.models.clone(),
                        classifier_predicted_label: None,
                        classifier_probabilities: None,
                        escalation: None,
                    }),
                });
            }
        }
    }

    // Prefer a low-tier eligible arm, else first eligible.
    let mut fallback_id: Option<&str> = None;
    for id in &req.candidates.models {
        if !eligible(req, id) {
            continue;
        }
        let Some(model) = catalog.by_id(id) else {
            continue;
        };
        if model.binding_preferring(preferred).is_none() {
            continue;
        }
        if model.tier == Tier::Low {
            fallback_id = Some(id.as_str());
            break;
        }
        if fallback_id.is_none() {
            fallback_id = Some(id.as_str());
        }
    }
    let id = fallback_id.ok_or(RouteError::NoEligibleProvider)?;
    let model = catalog.by_id(id).ok_or(RouteError::NoEligibleProvider)?;
    let binding = model
        .binding_preferring(preferred)
        .ok_or(RouteError::NoEligibleProvider)?;
    Ok(Decision {
        provider: binding.provider.clone(),
        model: model.id.clone().into(),
        effort: "low".into(),
        reason: "stub:baseline_fallback".into(),
        metadata: Some(RoutingMetadata {
            strategy: Some("stub".into()),
            policy_group: Some("baseline".into()),
            paired_model: None,
            paired_provider: None,
            candidate_models: req.candidates.models.clone(),
            classifier_predicted_label: None,
            classifier_probabilities: None,
            escalation: None,
        }),
    })
}

fn eligible(req: &Request, model_id: &str) -> bool {
    if req.candidates.hard_filter_violation(model_id).is_some() {
        return false;
    }
    if req.candidates.automatically_excludes(model_id) {
        return false;
    }
    req.candidates.models.iter().any(|m| m == model_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_core::{Candidates, StaticCatalog};
    use std::collections::HashSet;
    use std::sync::Arc;

    fn ctx() -> RouteCtx {
        RouteCtx::new(Arc::new(StaticCatalog))
    }

    fn all_candidates() -> Request {
        Request {
            candidates: Candidates {
                models: StaticCatalog.model_ids(),
                ..Candidates::default()
            },
            ..Request::default()
        }
    }

    #[tokio::test]
    async fn picks_configured_baseline() {
        let strategy = StubStrategy::new("gpt-4.1-nano");
        let decision = strategy.route(&ctx(), all_candidates()).await.unwrap();
        assert_eq!(decision.model, "gpt-4.1-nano");
        assert_eq!(decision.provider, "openai");
        assert_eq!(decision.reason, "stub:baseline");
        assert_eq!(
            decision
                .metadata
                .as_ref()
                .and_then(|m| m.strategy.as_deref()),
            Some("stub")
        );
    }

    #[tokio::test]
    async fn default_baseline_is_haiku() {
        let strategy = StubStrategy::default();
        let decision = strategy.route(&ctx(), all_candidates()).await.unwrap();
        assert_eq!(decision.model, DEFAULT_BASELINE_MODEL);
        assert_eq!(decision.provider, "anthropic");
        assert_eq!(decision.effort, "low");
    }

    #[tokio::test]
    async fn force_model_short_circuits() {
        let strategy = StubStrategy::default();
        let mut req = all_candidates();
        req.force_model = Some("claude-sonnet-4-5".into());
        let decision = strategy.route(&ctx(), req).await.unwrap();
        assert_eq!(decision.model, "claude-sonnet-4-5");
        assert_eq!(decision.reason, "force_model");
    }

    #[tokio::test]
    async fn falls_back_when_baseline_excluded() {
        let strategy = StubStrategy::new(DEFAULT_BASELINE_MODEL);
        let mut req = all_candidates();
        req.candidates.excluded_models = HashSet::from([DEFAULT_BASELINE_MODEL.to_string()]);
        req.candidates
            .models
            .retain(|m| m != DEFAULT_BASELINE_MODEL);
        let decision = strategy.route(&ctx(), req).await.unwrap();
        assert_ne!(decision.model, DEFAULT_BASELINE_MODEL);
        assert!(decision.reason.contains("baseline"));
        assert_eq!(
            StaticCatalog.by_id(&decision.model).unwrap().tier,
            Tier::Low
        );
    }

    #[tokio::test]
    async fn deterministic_across_calls() {
        let strategy = StubStrategy::default();
        let req = all_candidates();
        let a = strategy.route(&ctx(), req.clone()).await.unwrap();
        let b = strategy.route(&ctx(), req).await.unwrap();
        assert_eq!(a, b);
    }

    #[tokio::test]
    async fn baseline_model_accessor_returns_configured_id() {
        let strategy = StubStrategy::new("gpt-4.1-mini");
        assert_eq!(strategy.baseline_model(), "gpt-4.1-mini");
        assert_ne!(strategy.baseline_model(), "");
        assert_ne!(strategy.baseline_model(), "xyzzy");
    }

    #[tokio::test]
    async fn eligible_requires_model_listed_in_candidates() {
        let strategy = StubStrategy::new("gpt-4.1-nano");
        let mut req = all_candidates();
        // Keep nano as baseline but remove it from the candidate id list while leaving
        // other low-tier models. eligible()'s `models.iter().any(|m| m == model_id)`
        // must reject the unlisted baseline (kills == → !=).
        req.candidates.models.retain(|m| m != "gpt-4.1-nano");
        req.candidates.excluded_models.clear();
        let decision = strategy.route(&ctx(), req).await.unwrap();
        assert_ne!(decision.model, "gpt-4.1-nano");
        assert!(decision.reason.contains("baseline"));
    }
}

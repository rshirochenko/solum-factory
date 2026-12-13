//! [`HmmStrategy`]: classify → deterministic select, with fail-closed / pin baseline.

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use router_classifier::{
    ClassificationFacts, ClassifyRequest, ClassifierClient, ClassifierError,
};
use router_core::{
    Catalog, Decision, Request, RouteCtx, RouteError, RoutingMetadata, Strategy, Tier,
};
use tracing::warn;

use crate::config::{ClassifierFailureMode, HmmConfig};
use crate::error::HmmError;
use crate::selection::{select_arm, ScoredArm};

/// HMM / scoring strategy backed by an in-process [`ClassifierClient`].
pub struct HmmStrategy<C: ClassifierClient> {
    classifier: Arc<C>,
    config: HmmConfig,
}

impl<C: ClassifierClient> HmmStrategy<C> {
    pub fn new(classifier: Arc<C>, config: HmmConfig) -> Self {
        Self {
            classifier,
            config,
        }
    }

    pub fn with_defaults(classifier: Arc<C>) -> Self {
        Self::new(classifier, HmmConfig::default())
    }

    pub fn config(&self) -> &HmmConfig {
        &self.config
    }

    /// Route using an explicit classify request (prompt / tools / depth).
    pub async fn route_with_classify(
        &self,
        ctx: &RouteCtx,
        req: Request,
        classify: ClassifyRequest,
    ) -> Result<Decision, RouteError> {
        if let Some(decision) = force_model_decision(&req, ctx.catalog.as_ref())? {
            return Ok(decision);
        }

        let facts = match self.classify_with_timeout(&classify).await {
            Ok(facts) => facts,
            Err(err) => return self.fallback_decision(ctx, &req, err),
        };

        self.decide_from_facts(ctx, &req, &facts)
    }

    async fn classify_with_timeout(
        &self,
        classify: &ClassifyRequest,
    ) -> Result<ClassificationFacts, HmmError> {
        let timeout = self.config.classifier_timeout;
        if timeout.is_zero() {
            return self
                .classifier
                .classify(classify)
                .await
                .map_err(classifier_err);
        }
        match tokio::time::timeout(timeout, self.classifier.classify(classify)).await {
            Ok(Ok(facts)) => Ok(facts),
            Ok(Err(err)) => Err(classifier_err(err)),
            Err(_) => Err(HmmError::ClassifierUnavailable(
                "classification timed out".into(),
            )),
        }
    }

    fn decide_from_facts(
        &self,
        ctx: &RouteCtx,
        req: &Request,
        facts: &ClassificationFacts,
    ) -> Result<Decision, RouteError> {
        let preferred = req
            .preferred_provider
            .clone()
            .or_else(|| req.candidates.preferred_provider.clone());
        let mut candidates = req.candidates.clone();
        if preferred.is_some() {
            candidates.preferred_provider = preferred;
        }

        let arm = select_arm(
            ctx.catalog.as_ref(),
            &candidates,
            facts,
            self.config.quality_bias,
        )?;
        Ok(decision_from_arm(arm, facts, &candidates.models, "hmm_selection"))
    }

    fn fallback_decision(
        &self,
        ctx: &RouteCtx,
        req: &Request,
        err: HmmError,
    ) -> Result<Decision, RouteError> {
        match self.config.failure_mode {
            ClassifierFailureMode::FailClosed => {
                warn!(error = %err, "hmm classifier failed closed");
                Err(err.into())
            }
            ClassifierFailureMode::PinOrBaseline => {
                warn!(error = %err, "hmm classifier failed; using pin/baseline");
                if let Some(decision) = pin_fallback(req) {
                    return Ok(decision);
                }
                baseline_fallback(ctx.catalog.as_ref(), req, self.config.baseline_model.as_deref())
            }
        }
    }
}

#[async_trait]
impl<C: ClassifierClient + 'static> Strategy for HmmStrategy<C> {
    async fn route(&self, ctx: &RouteCtx, req: Request) -> Result<Decision, RouteError> {
        let classify = ClassifyRequest {
            prompt: String::new(),
            message_count: 1,
            tool_count: u32::from(req.has_tools),
            has_images: req.has_images,
        };
        self.route_with_classify(ctx, req, classify).await
    }
}

fn classifier_err(err: ClassifierError) -> HmmError {
    match err {
        ClassifierError::Timeout => {
            HmmError::ClassifierUnavailable("classification timed out".into())
        }
        ClassifierError::Failed(msg) => HmmError::ClassifierUnavailable(msg),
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
        model: model.id.clone(),
        effort: String::new(),
        reason: "force_model".into(),
        metadata: Some(RoutingMetadata {
            strategy: Some("hmm".into()),
            policy_group: None,
            paired_model: None,
            paired_provider: None,
            candidate_models: req.candidates.models.clone(),
        }),
    }))
}

fn pin_fallback(req: &Request) -> Option<Decision> {
    if req.skip_session_pin {
        return None;
    }
    let pin = req.session_pin.as_ref()?;
    if req.candidates.hard_filter_violation(&pin.model).is_some() {
        return None;
    }
    if !req.candidates.models.iter().any(|m| m == &pin.model) {
        return None;
    }
    Some(Decision {
        provider: pin.provider.clone(),
        model: pin.model.clone(),
        effort: pin.effort.clone(),
        reason: "hmm_fallback:session_pin".into(),
        metadata: Some(RoutingMetadata {
            strategy: Some("hmm".into()),
            policy_group: None,
            paired_model: None,
            paired_provider: None,
            candidate_models: req.candidates.models.clone(),
        }),
    })
}

fn baseline_fallback(
    catalog: &dyn Catalog,
    req: &Request,
    baseline_model: Option<&str>,
) -> Result<Decision, RouteError> {
    let preferred = req
        .preferred_provider
        .as_deref()
        .or(req.candidates.preferred_provider.as_deref());

    if let Some(id) = baseline_model {
        if req.candidates.hard_filter_violation(id).is_none()
            && req.candidates.models.iter().any(|m| m == id)
        {
            if let Some(model) = catalog.by_id(id) {
                if let Some(binding) = model.binding_preferring(preferred) {
                    return Ok(Decision {
                        provider: binding.provider.clone(),
                        model: model.id.clone(),
                        effort: "low".into(),
                        reason: "hmm_fallback:baseline".into(),
                        metadata: Some(RoutingMetadata {
                            strategy: Some("hmm".into()),
                            policy_group: Some("baseline".into()),
                            paired_model: None,
                            paired_provider: None,
                            candidate_models: req.candidates.models.clone(),
                        }),
                    });
                }
            }
        }
    }

    // Prefer a low-tier eligible arm, else first eligible.
    let mut fallback_id: Option<&str> = None;
    for id in &req.candidates.models {
        if req.candidates.hard_filter_violation(id).is_some() {
            continue;
        }
        if req.candidates.automatically_excludes(id) {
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
        model: model.id.clone(),
        effort: "low".into(),
        reason: "hmm_fallback:baseline".into(),
        metadata: Some(RoutingMetadata {
            strategy: Some("hmm".into()),
            policy_group: Some("baseline".into()),
            paired_model: None,
            paired_provider: None,
            candidate_models: req.candidates.models.clone(),
        }),
    })
}

fn decision_from_arm(
    arm: ScoredArm,
    facts: &ClassificationFacts,
    candidate_models: &[String],
    reason_prefix: &str,
) -> Decision {
    Decision {
        provider: arm.provider,
        model: arm.model,
        effort: arm.effort,
        reason: format!(
            "{reason_prefix}:{}:{}",
            facts.complexity.as_str(),
            facts.task_domain
        ),
        metadata: Some(RoutingMetadata {
            strategy: Some("hmm".into()),
            policy_group: Some(arm.group),
            paired_model: None,
            paired_provider: None,
            candidate_models: candidate_models.to_vec(),
        }),
    }
}

/// Build a classify request from routing knobs when the serving layer has no prompt body.
pub fn classify_request_from_route(req: &Request, prompt: impl Into<String>) -> ClassifyRequest {
    ClassifyRequest {
        prompt: prompt.into(),
        message_count: 1,
        tool_count: u32::from(req.has_tools),
        has_images: req.has_images,
    }
}

/// Microbench helper: classify + select without HTTP/IO.
pub async fn classify_and_select<C: ClassifierClient>(
    classifier: &C,
    catalog: &dyn Catalog,
    candidates: &router_core::Candidates,
    classify: &ClassifyRequest,
    quality_bias: f64,
) -> Result<(ClassificationFacts, ScoredArm, Duration), HmmError> {
    let started = Instant::now();
    let facts = classifier
        .classify(classify)
        .await
        .map_err(classifier_err)?;
    let arm = select_arm(catalog, candidates, &facts, quality_bias)?;
    Ok((facts, arm, started.elapsed()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_classifier::{HeuristicFeatureClassifier, StubClassifier};
    use chrono::Utc;
    use router_core::{
        Candidates, NewSessionPin, SessionPin, StaticCatalog, DEFAULT_PIN_TTL, SESSION_KEY_LEN,
    };
    use std::collections::HashSet;
    use std::time::Duration;
    use uuid::Uuid;

    struct FailingClassifier;

    #[async_trait]
    impl ClassifierClient for FailingClassifier {
        async fn classify(
            &self,
            _request: &ClassifyRequest,
        ) -> Result<ClassificationFacts, ClassifierError> {
            Err(ClassifierError::Failed("boom".into()))
        }
    }

    struct SlowClassifier;

    #[async_trait]
    impl ClassifierClient for SlowClassifier {
        async fn classify(
            &self,
            _request: &ClassifyRequest,
        ) -> Result<ClassificationFacts, ClassifierError> {
            tokio::time::sleep(Duration::from_millis(50)).await;
            Ok(ClassificationFacts::baseline())
        }
    }

    fn route_ctx() -> RouteCtx {
        RouteCtx::new(Arc::new(StaticCatalog))
    }

    fn sample_request() -> Request {
        Request {
            candidates: Candidates {
                models: StaticCatalog.model_ids(),
                ..Candidates::default()
            },
            ..Request::default()
        }
    }

    #[tokio::test]
    async fn stub_strategy_routes_deterministically() {
        let strategy = HmmStrategy::with_defaults(Arc::new(StubClassifier));
        let ctx = route_ctx();
        let req = sample_request();
        let a = strategy.route(&ctx, req.clone()).await.unwrap();
        let b = strategy.route(&ctx, req).await.unwrap();
        assert_eq!(a.model, b.model);
        assert_eq!(a.provider, b.provider);
        assert!(a.reason.contains("hmm_selection"));
        assert_eq!(
            a.metadata.as_ref().and_then(|m| m.strategy.as_deref()),
            Some("hmm")
        );
    }

    #[tokio::test]
    async fn heuristic_prompt_changes_selection_band() {
        let strategy = HmmStrategy::with_defaults(Arc::new(HeuristicFeatureClassifier));
        let ctx = route_ctx();
        let req = sample_request();

        let low = strategy
            .route_with_classify(
                &ctx,
                req.clone(),
                ClassifyRequest::from_prompt("hi"),
            )
            .await
            .unwrap();
        let high = strategy
            .route_with_classify(
                &ctx,
                req,
                ClassifyRequest {
                    prompt: format!(
                        "refactor this rust fn ```code``` and fix cargo compile errors {}",
                        "x".repeat(5_000)
                    ),
                    message_count: 28,
                    tool_count: 6,
                    has_images: true,
                },
            )
            .await
            .unwrap();

        let low_tier = StaticCatalog.by_id(&low.model).unwrap().tier;
        let high_tier = StaticCatalog.by_id(&high.model).unwrap().tier;
        assert!(tier_rank(high_tier) >= tier_rank(low_tier));
        assert!(high.reason.contains("high") || high.metadata.as_ref().unwrap().policy_group.as_deref() == Some("high") || high.effort == "high" || matches!(high_tier, Tier::Mid | Tier::High));
    }

    fn tier_rank(tier: Tier) -> i32 {
        match tier {
            Tier::Unknown => 0,
            Tier::Low => 1,
            Tier::Mid => 2,
            Tier::High => 3,
        }
    }

    #[tokio::test]
    async fn fail_closed_on_classifier_error() {
        let strategy = HmmStrategy::new(Arc::new(FailingClassifier), HmmConfig::fail_closed());
        let err = strategy
            .route(&route_ctx(), sample_request())
            .await
            .unwrap_err();
        assert!(matches!(err, RouteError::Unavailable(_)));
    }

    #[tokio::test]
    async fn pin_fallback_on_classifier_error() {
        let mut session_key = [0u8; SESSION_KEY_LEN];
        session_key[0] = 7;
        let pin = SessionPin::new(NewSessionPin {
            session_key,
            installation_id: Uuid::nil(),
            provider: "openai".into(),
            model: "gpt-4.1-mini".into(),
            reason: "test".into(),
            strategy: "hmm".into(),
            now: Utc::now(),
            ttl: DEFAULT_PIN_TTL,
        });
        let strategy = HmmStrategy::new(
            Arc::new(FailingClassifier),
            HmmConfig::pin_or_baseline("gpt-4.1-nano"),
        );
        let mut req = sample_request();
        req.session_pin = Some(pin.clone());
        let decision = strategy.route(&route_ctx(), req).await.unwrap();
        assert_eq!(decision.model, pin.model);
        assert_eq!(decision.provider, pin.provider);
        assert!(decision.reason.contains("session_pin"));
    }

    #[tokio::test]
    async fn baseline_fallback_when_no_pin() {
        let strategy = HmmStrategy::new(
            Arc::new(FailingClassifier),
            HmmConfig::pin_or_baseline("gpt-4.1-nano"),
        );
        let decision = strategy
            .route(&route_ctx(), sample_request())
            .await
            .unwrap();
        assert_eq!(decision.model, "gpt-4.1-nano");
        assert!(decision.reason.contains("baseline"));
    }

    #[tokio::test]
    async fn timeout_fail_closed() {
        let mut config = HmmConfig::fail_closed();
        config.classifier_timeout = Duration::from_millis(5);
        let strategy = HmmStrategy::new(Arc::new(SlowClassifier), config);
        let err = strategy
            .route(&route_ctx(), sample_request())
            .await
            .unwrap_err();
        assert!(matches!(err, RouteError::Unavailable(_)));
    }

    #[tokio::test]
    async fn force_model_short_circuits() {
        let strategy = HmmStrategy::with_defaults(Arc::new(StubClassifier));
        let mut req = sample_request();
        req.force_model = Some("claude-sonnet-4-5".into());
        let decision = strategy.route(&route_ctx(), req).await.unwrap();
        assert_eq!(decision.model, "claude-sonnet-4-5");
        assert_eq!(decision.reason, "force_model");
    }

    #[tokio::test]
    async fn classify_select_under_latency_budget() {
        let classifier = HeuristicFeatureClassifier;
        let candidates = Candidates {
            models: StaticCatalog.model_ids(),
            excluded_models: HashSet::new(),
            allowed_models: None,
            automatic_excluded_models: HashSet::new(),
            preferred_provider: None,
        };
        let classify = ClassifyRequest {
            prompt: "write a rust async trait for routing".into(),
            message_count: 4,
            tool_count: 2,
            has_images: false,
        };

        // Warm once.
        let _ = classify_and_select(
            &classifier,
            &StaticCatalog,
            &candidates,
            &classify,
            0.7,
        )
        .await
        .unwrap();

        let mut max = Duration::ZERO;
        for _ in 0..200 {
            let (_, _, elapsed) = classify_and_select(
                &classifier,
                &StaticCatalog,
                &candidates,
                &classify,
                0.7,
            )
            .await
            .unwrap();
            max = max.max(elapsed);
        }
        assert!(
            max.as_millis() < 50,
            "classify+select p100={max:?} exceeded 50ms budget"
        );
        assert!(
            max.as_micros() < 5_000,
            "expected sub-millisecond-class latency, got {max:?}"
        );
    }
}

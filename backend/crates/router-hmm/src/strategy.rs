//! [`HmmStrategy`]: classify → deterministic select, with fail-closed / pin baseline.

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use router_classifier::{ClassificationFacts, ClassifierClient, ClassifierError, ClassifyRequest};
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
        Self { classifier, config }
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
            .as_ref()
            .map(|p| p.as_str().to_string())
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
        Ok(decision_from_arm(
            arm,
            facts,
            &candidates.models,
            "hmm_selection",
        ))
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
                baseline_fallback(
                    ctx.catalog.as_ref(),
                    req,
                    self.config.baseline_model.as_deref(),
                )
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
        model: model.id.clone().into(),
        effort: String::new(),
        reason: "force_model".into(),
        metadata: Some(RoutingMetadata {
            strategy: Some("hmm".into()),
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

fn pin_fallback(req: &Request) -> Option<Decision> {
    if req.skip_session_pin {
        return None;
    }
    let pin = req.session_pin.as_ref()?;
    if req.candidates.hard_filter_violation(&pin.model).is_some() {
        return None;
    }
    if !req
        .candidates
        .models
        .iter()
        .any(|m| m == pin.model.as_str())
    {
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
            classifier_predicted_label: None,
            classifier_probabilities: None,
            escalation: None,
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
                        model: model.id.clone().into(),
                        effort: "low".into(),
                        reason: "hmm_fallback:baseline".into(),
                        metadata: Some(RoutingMetadata {
                            strategy: Some("hmm".into()),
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
        model: model.id.clone().into(),
        effort: "low".into(),
        reason: "hmm_fallback:baseline".into(),
        metadata: Some(RoutingMetadata {
            strategy: Some("hmm".into()),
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

fn decision_from_arm(
    arm: ScoredArm,
    facts: &ClassificationFacts,
    candidate_models: &[String],
    reason_prefix: &str,
) -> Decision {
    let predicted = soft_ordinal_label(facts.complexity);
    Decision {
        provider: arm.provider.into(),
        model: arm.model.into(),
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
            classifier_predicted_label: Some(predicted.to_string()),
            classifier_probabilities: Some(soft_ordinal_probs(facts)),
            escalation: None,
        }),
    }
}

fn soft_ordinal_label(complexity: router_classifier::ComplexityTier) -> &'static str {
    match complexity {
        router_classifier::ComplexityTier::Low => "low",
        router_classifier::ComplexityTier::Mid => "medium",
        router_classifier::ComplexityTier::High => "high",
    }
}

/// Soft three-band distribution matching [`ComplexityTier`] (no invented `maximum`).
fn soft_ordinal_probs(facts: &ClassificationFacts) -> std::collections::BTreeMap<String, f64> {
    let predicted = soft_ordinal_label(facts.complexity);
    let conf = facts.confidence.clamp(0.0, 1.0);
    let labels = ["low", "medium", "high"];
    let rest = (1.0 - conf) / 2.0;
    labels
        .into_iter()
        .map(|label| {
            let mass = if label == predicted { conf } else { rest };
            (label.to_string(), mass)
        })
        .collect()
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
    use chrono::Utc;
    use router_classifier::{HeuristicFeatureClassifier, StubClassifier};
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

    struct FixedFactsClassifier {
        facts: ClassificationFacts,
    }

    #[async_trait]
    impl ClassifierClient for FixedFactsClassifier {
        async fn classify(
            &self,
            _request: &ClassifyRequest,
        ) -> Result<ClassificationFacts, ClassifierError> {
            Ok(self.facts.clone())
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
            .route_with_classify(&ctx, req.clone(), ClassifyRequest::from_prompt("hi"))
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
        assert!(
            high.reason.contains("high")
                || high.metadata.as_ref().unwrap().policy_group.as_deref() == Some("high")
                || high.effort == "high"
                || matches!(high_tier, Tier::Mid | Tier::High)
        );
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
    async fn baseline_fallback_skips_hard_filtered_baseline_even_if_listed() {
        // hard_filter_violation.is_none() AND listed — both required. Mutating
        // `&&`→`||` or `==`→`!=` would still serve an excluded baseline.
        let strategy = HmmStrategy::new(
            Arc::new(FailingClassifier),
            HmmConfig::pin_or_baseline("gpt-4.1-nano"),
        );
        let mut req = sample_request();
        req.candidates.excluded_models = HashSet::from(["gpt-4.1-nano".into()]);
        // Keep baseline id in the models vec so a broken `||` / `!=` would still hit it.
        if !req.candidates.models.iter().any(|m| m == "gpt-4.1-nano") {
            req.candidates.models.push("gpt-4.1-nano".into());
        }
        let decision = strategy.route(&route_ctx(), req).await.unwrap();
        assert_ne!(
            decision.model, "gpt-4.1-nano",
            "hard-filtered baseline must not be served"
        );
        assert!(decision.reason.contains("fallback") || decision.reason.contains("baseline"));
    }

    #[tokio::test]
    async fn baseline_fallback_with_only_baseline_candidate() {
        let strategy = HmmStrategy::new(
            Arc::new(FailingClassifier),
            HmmConfig::pin_or_baseline("gpt-4.1-nano"),
        );
        let mut req = sample_request();
        req.candidates.models = vec!["gpt-4.1-nano".into()];
        req.candidates.excluded_models.clear();
        let decision = strategy.route(&route_ctx(), req).await.unwrap();
        assert_eq!(decision.model, "gpt-4.1-nano");
        assert!(decision.reason.contains("baseline"));
    }

    #[tokio::test]
    async fn baseline_fallback_requires_baseline_id_present_in_candidates() {
        // `any(|m| m == id)` must be true — mutating `==`→`!=` would treat
        // "some other model exists" as permission to serve the missing baseline.
        let strategy = HmmStrategy::new(
            Arc::new(FailingClassifier),
            HmmConfig::pin_or_baseline("gpt-4.1-nano"),
        );
        let mut req = sample_request();
        req.candidates.models = vec!["claude-haiku-4-5".into()];
        req.candidates.excluded_models.clear();
        let decision = strategy.route(&route_ctx(), req).await.unwrap();
        assert_eq!(
            decision.model, "claude-haiku-4-5",
            "must not resurrect a baseline absent from candidates.models"
        );
        assert_ne!(decision.model, "gpt-4.1-nano");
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
    async fn soft_ordinal_metadata_uses_medium_band_label_and_split_probs() {
        use router_classifier::ComplexityTier;

        let facts = ClassificationFacts {
            task_domain: "code".into(),
            complexity: ComplexityTier::Mid,
            cost_sensitivity: 0.5,
            latency_sensitivity: 0.5,
            confidence: 0.7,
        };
        let strategy = HmmStrategy::with_defaults(Arc::new(FixedFactsClassifier {
            facts: facts.clone(),
        }));
        let decision = strategy
            .route_with_classify(
                &route_ctx(),
                sample_request(),
                ClassifyRequest::from_prompt("x"),
            )
            .await
            .unwrap();
        let meta = decision.metadata.expect("routing metadata");
        assert_eq!(
            meta.classifier_predicted_label.as_deref(),
            Some("medium"),
            "ordinal label must be 'medium', not ComplexityTier::as_str 'mid'"
        );
        let probs = meta.classifier_probabilities.expect("classifier probs");
        assert!((probs["medium"] - 0.7).abs() < 1e-12);
        assert!((probs["low"] - 0.15).abs() < 1e-12);
        assert!((probs["high"] - 0.15).abs() < 1e-12);
        let sum: f64 = probs.values().sum();
        assert!((sum - 1.0).abs() < 1e-12);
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
        let _ = classify_and_select(&classifier, &StaticCatalog, &candidates, &classify, 0.7)
            .await
            .unwrap();

        let mut max = Duration::ZERO;
        for _ in 0..200 {
            let (_, _, elapsed) =
                classify_and_select(&classifier, &StaticCatalog, &candidates, &classify, 0.7)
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

    #[tokio::test]
    async fn skip_session_pin_and_ineligible_pin_fall_through_to_baseline() {
        let strategy = HmmStrategy::new(
            Arc::new(FailingClassifier),
            HmmConfig::pin_or_baseline("gpt-4.1-nano"),
        );
        let mut session_key = [0u8; SESSION_KEY_LEN];
        session_key[0] = 3;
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

        // skip_session_pin must ignore an otherwise valid pin.
        let mut skipped = sample_request();
        skipped.session_pin = Some(pin.clone());
        skipped.skip_session_pin = true;
        let decision = strategy.route(&route_ctx(), skipped).await.unwrap();
        assert_eq!(decision.model, "gpt-4.1-nano");
        assert!(decision.reason.contains("baseline"));

        // Pin model absent from candidates must not win (kills contains check mutants).
        let mut missing = sample_request();
        missing.session_pin = Some(pin);
        missing.candidates.models = vec!["gpt-4.1-nano".into()];
        let decision = strategy.route(&route_ctx(), missing).await.unwrap();
        assert_eq!(decision.model, "gpt-4.1-nano");
        assert!(decision.reason.contains("baseline"));
    }

    #[tokio::test]
    async fn hard_excluded_baseline_falls_through_to_low_tier_pool() {
        let strategy = HmmStrategy::new(
            Arc::new(FailingClassifier),
            HmmConfig::pin_or_baseline("gpt-4.1-nano"),
        );
        let mut req = sample_request();
        req.candidates.excluded_models = HashSet::from(["gpt-4.1-nano".into()]);
        req.candidates.models.retain(|id| id != "gpt-4.1-nano");
        // Keep a known low-tier openai arm so fallback can resolve.
        if !req.candidates.models.iter().any(|m| m == "gpt-5-nano") {
            req.candidates.models.push("gpt-5-nano".into());
        }
        let decision = strategy.route(&route_ctx(), req).await.unwrap();
        assert_ne!(decision.model, "gpt-4.1-nano");
        assert!(decision.reason.contains("baseline"));
        assert_eq!(
            StaticCatalog.by_id(&decision.model).unwrap().tier,
            Tier::Low
        );
    }

    #[test]
    fn classify_request_from_route_copies_prompt_tools_and_images() {
        let req = Request {
            has_tools: true,
            has_images: true,
            ..Request::default()
        };
        let classify = classify_request_from_route(&req, "route prompt body");
        assert_eq!(classify.prompt, "route prompt body");
        assert_eq!(classify.tool_count, 1);
        assert!(classify.has_images);
        assert_eq!(classify.message_count, 1);

        let plain = classify_request_from_route(&Request::default(), "");
        assert!(plain.prompt.is_empty());
        assert_eq!(plain.tool_count, 0);
        assert!(!plain.has_images);
    }
}

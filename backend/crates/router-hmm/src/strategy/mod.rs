//! [`HmmStrategy`]: classify → deterministic select, with fail-closed / pin baseline.

mod classify;
mod fallback;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use async_trait::async_trait;
use router_classifier::{ClassificationFacts, ClassifierClient, ClassifyRequest};
use router_core::{Decision, Request, RouteCtx, RouteError, Strategy};
use tracing::warn;

use crate::config::{ClassifierFailureMode, HmmConfig};
use crate::error::HmmError;
use crate::selection::select_arm;

use classify::classifier_err;
use fallback::{baseline_fallback, decision_from_arm, force_model_decision, pin_fallback};

pub use classify::{classify_and_select, classify_request_from_route};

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

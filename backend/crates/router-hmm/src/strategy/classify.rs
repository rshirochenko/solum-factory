//! Classifier glue: error mapping, soft-ordinal labels/probs, classify helpers.

use std::time::{Duration, Instant};

use router_classifier::{ClassificationFacts, ClassifierClient, ClassifierError, ClassifyRequest};
use router_core::{Catalog, Request};

use crate::error::HmmError;
use crate::selection::{select_arm, ScoredArm};

pub(super) fn classifier_err(err: ClassifierError) -> HmmError {
    match err {
        ClassifierError::Timeout => {
            HmmError::ClassifierUnavailable("classification timed out".into())
        }
        ClassifierError::Failed(msg) => HmmError::ClassifierUnavailable(msg),
    }
}

pub(super) fn soft_ordinal_label(complexity: router_classifier::ComplexityTier) -> &'static str {
    match complexity {
        router_classifier::ComplexityTier::Low => "low",
        router_classifier::ComplexityTier::Mid => "medium",
        router_classifier::ComplexityTier::High => "high",
    }
}

/// Soft three-band distribution matching [`ComplexityTier`] (no invented `maximum`).
pub(super) fn soft_ordinal_probs(
    facts: &ClassificationFacts,
) -> std::collections::BTreeMap<String, f64> {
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

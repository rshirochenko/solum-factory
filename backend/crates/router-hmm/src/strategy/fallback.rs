//! Decision fallbacks: force-model, session-pin, baseline, and scored-arm → Decision.

use router_classifier::ClassificationFacts;
use router_core::{Catalog, Decision, Request, RouteError, RoutingMetadata, Tier};

use crate::selection::ScoredArm;

use super::classify::{soft_ordinal_label, soft_ordinal_probs};

pub(super) fn force_model_decision(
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

pub(super) fn pin_fallback(req: &Request) -> Option<Decision> {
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

pub(super) fn baseline_fallback(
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

pub(super) fn decision_from_arm(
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

use router_core::{Catalog, Decision, ModelId, ProviderId, RoutingMetadata};

/// One recorded dispatch attempt.
#[derive(Debug, Clone, PartialEq)]
pub struct FailoverAttempt {
    pub model: ModelId,
    pub provider: ProviderId,
    pub ok: bool,
    pub status: Option<u16>,
    pub error: Option<String>,
    pub rescued: bool,
}

/// Trace produced by a successful or exhausted failover run.
#[derive(Debug, Clone, PartialEq)]
pub struct FailoverTrace {
    pub attempts: Vec<FailoverAttempt>,
    pub failed_models: Vec<ModelId>,
    /// True when the winning decision was the dedicated rescue candidate.
    pub rescued: bool,
    pub decision: Decision,
}

impl FailoverTrace {
    pub fn attempt_count(&self) -> usize {
        self.attempts.len()
    }
}

/// Ordered failover plan: primary → fallbacks → optional rescue.
#[derive(Debug, Clone, PartialEq)]
pub struct FailoverPlan {
    pub primary: Decision,
    pub fallbacks: Vec<Decision>,
    pub rescue: Option<Decision>,
}

impl FailoverPlan {
    pub fn new(primary: Decision) -> Self {
        Self {
            primary,
            fallbacks: Vec::new(),
            rescue: None,
        }
    }

    pub fn with_fallbacks(mut self, fallbacks: Vec<Decision>) -> Self {
        self.fallbacks = fallbacks;
        self
    }

    pub fn with_rescue(mut self, rescue: Option<Decision>) -> Self {
        self.rescue = rescue;
        self
    }

    /// Flatten into attempt order (primary, fallbacks, rescue), de-duplicating
    /// identical provider+model pairs.
    pub fn ordered_candidates(&self) -> Vec<(Decision, bool)> {
        let mut out = Vec::new();
        let mut seen = Vec::new();
        let push = |out: &mut Vec<(Decision, bool)>,
                    seen: &mut Vec<(router_core::ProviderId, router_core::ModelId)>,
                    decision: Decision,
                    rescued: bool| {
            let key = (decision.provider.clone(), decision.model.clone());
            if seen.iter().any(|s| s == &key) {
                return;
            }
            seen.push(key);
            out.push((decision, rescued));
        };

        push(&mut out, &mut seen, self.primary.clone(), false);
        for fb in &self.fallbacks {
            push(&mut out, &mut seen, fb.clone(), false);
        }
        if let Some(rescue) = &self.rescue {
            push(&mut out, &mut seen, rescue.clone(), true);
        }
        out
    }
}

/// Build a [`FailoverPlan`] from a primary decision and remaining candidates.
///
/// Fallbacks prefer **different providers** first (sibling rescue style), then
/// same-provider alternatives. An optional `rescue_model` is appended last and
/// marked as the rescue arm.
pub fn build_failover_plan(
    catalog: &dyn Catalog,
    primary: Decision,
    candidate_models: &[String],
    preferred_provider: Option<&str>,
    rescue_model: Option<&str>,
) -> FailoverPlan {
    let mut other_provider = Vec::new();
    let mut same_provider = Vec::new();

    for model_id in candidate_models {
        if model_id == primary.model.as_str() {
            continue;
        }
        let Some(model) = catalog.by_id(model_id) else {
            continue;
        };
        let Some(binding) = model.binding_preferring(preferred_provider) else {
            continue;
        };
        let decision = Decision {
            provider: binding.provider.clone(),
            model: model.id.clone().into(),
            effort: primary.effort.clone(),
            reason: format!("failover:{}", primary.reason),
            metadata: Some(RoutingMetadata {
                strategy: primary.metadata.as_ref().and_then(|m| m.strategy.clone()),
                policy_group: Some("failover".into()),
                paired_model: None,
                paired_provider: None,
                candidate_models: candidate_models.to_vec(),
                classifier_predicted_label: None,
                classifier_probabilities: None,
                escalation: None,
            }),
        };
        if binding.provider == primary.provider {
            same_provider.push(decision);
        } else {
            other_provider.push(decision);
        }
    }

    let mut fallbacks = other_provider;
    fallbacks.append(&mut same_provider);

    let rescue = rescue_model.and_then(|model_id| {
        let model = catalog.by_id(model_id)?;
        let binding = model.binding_preferring(preferred_provider)?;
        Some(Decision {
            provider: binding.provider.clone(),
            model: model.id.clone().into(),
            effort: primary.effort.clone(),
            reason: format!("rescue:{}", primary.reason),
            metadata: Some(RoutingMetadata {
                strategy: primary.metadata.as_ref().and_then(|m| m.strategy.clone()),
                policy_group: Some("rescue".into()),
                paired_model: None,
                paired_provider: None,
                candidate_models: candidate_models.to_vec(),
                classifier_predicted_label: None,
                classifier_probabilities: None,
                escalation: None,
            }),
        })
    });

    FailoverPlan {
        primary,
        fallbacks,
        rescue,
    }
}

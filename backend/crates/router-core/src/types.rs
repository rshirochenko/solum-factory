use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::candidates::Candidates;
use crate::ids::{ModelId, ProviderId};
use crate::session_pin::SessionPin;

/// Ingress routing request (domain shape; fields grow with later issues).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Request {
    pub candidates: Candidates,
    pub force_model: Option<ModelId>,
    pub has_tools: bool,
    pub has_images: bool,
    pub skip_session_pin: bool,
    pub preferred_provider: Option<ProviderId>,
    pub session_pin: Option<SessionPin>,
}

/// Strategy routing decision.
///
/// `PartialEq` only: metadata may carry classifier probability floats.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Decision {
    pub provider: ProviderId,
    pub model: ModelId,
    pub effort: String,
    pub reason: String,
    pub metadata: Option<RoutingMetadata>,
}

impl Decision {
    pub fn new(
        provider: impl Into<ProviderId>,
        model: impl Into<ModelId>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
            effort: String::new(),
            reason: reason.into(),
            metadata: None,
        }
    }
}

/// Escalation / floor intervention attached to a routing decision.
///
/// Mirrors upstream `router/escalation.Decision`. `constrained == true` means
/// floor routing was applied (`router_serving::routing_applied`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EscalationDecision {
    pub baseline: String,
    pub effective: String,
    /// e.g. `floor`, `promoted`, `shadow`.
    pub outcome: String,
    /// When true, floor routing constrained the served decision.
    pub constrained: bool,
}

/// Optional routing metadata attached to a decision.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RoutingMetadata {
    pub strategy: Option<String>,
    pub policy_group: Option<String>,
    pub paired_model: Option<String>,
    pub paired_provider: Option<String>,
    pub candidate_models: Vec<String>,
    /// Classifier predicted ordinal / complexity label (e.g. `high`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classifier_predicted_label: Option<String>,
    /// Soft ordinal-band probabilities used by ordinal-tail shadow telemetry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classifier_probabilities: Option<BTreeMap<String, f64>>,
    /// Floor / escalation intervention (upstream `Metadata.Escalation`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalation: Option<EscalationDecision>,
}

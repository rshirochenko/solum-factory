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
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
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

/// Optional routing metadata attached to a decision.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoutingMetadata {
    pub strategy: Option<String>,
    pub policy_group: Option<String>,
    pub paired_model: Option<String>,
    pub paired_provider: Option<String>,
    pub candidate_models: Vec<String>,
}

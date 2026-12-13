use serde::{Deserialize, Serialize};

/// Ingress routing request (scaffold; fields grow in later issues).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Request {
    pub force_model: Option<String>,
}

/// Eligible candidate set after serving-side filtering.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Candidates {
    pub models: Vec<String>,
}

/// Strategy routing decision.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Decision {
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub reason: String,
    pub metadata: Option<RoutingMetadata>,
}

/// Optional routing metadata attached to a decision.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoutingMetadata {
    pub strategy: Option<String>,
}

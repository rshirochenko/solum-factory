//! Routing-distribution projection types (admin / HMM preview).

use serde::{Deserialize, Serialize};

/// One model's share of a projected distribution point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelShare {
    pub model: String,
    pub share: f64,
}

/// Projected model mix at one quality-bias dial position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DistributionPoint {
    pub quality_bias: f64,
    pub models: Vec<ModelShare>,
    pub projected_cost_per_1k_input_usd: f64,
}

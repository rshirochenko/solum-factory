use router_core::{CoreError, RouteError};
use thiserror::Error;

use crate::failover::FailoverError;

/// Errors raised by the serving turn loop.
#[derive(Debug, Error)]
pub enum ServingError {
    #[error("serving failed: {0}")]
    Failed(String),

    #[error("force_model unknown: {model}")]
    ForceModelUnknown { model: String },

    #[error("force_model excluded: {model}")]
    ForceModelExcluded { model: String },

    #[error("force_model lacks required capability: {model} ({reason})")]
    ForceModelIncapable { model: String, reason: String },

    #[error("no eligible candidates after turn filters")]
    NoEligibleCandidates,

    #[error(transparent)]
    Failover(#[from] FailoverError),

    #[error(transparent)]
    Route(#[from] RouteError),

    #[error(transparent)]
    Core(#[from] CoreError),
}

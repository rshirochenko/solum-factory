use thiserror::Error;

use router_core::RouteError;

/// HMM selection errors.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum HmmError {
    #[error("no eligible candidates")]
    NoCandidates,

    #[error("classifier unavailable: {0}")]
    ClassifierUnavailable(String),

    #[error("selection failed: {0}")]
    Failed(String),
}

impl From<HmmError> for RouteError {
    fn from(value: HmmError) -> Self {
        match value {
            HmmError::NoCandidates => RouteError::NoEligibleProvider,
            HmmError::ClassifierUnavailable(msg) => RouteError::Unavailable(msg),
            HmmError::Failed(msg) => RouteError::Unavailable(msg),
        }
    }
}

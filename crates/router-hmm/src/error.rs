use thiserror::Error;

/// HMM selection errors.
#[derive(Debug, Error)]
pub enum HmmError {
    #[error("no eligible candidates")]
    NoCandidates,

    #[error("selection failed: {0}")]
    Failed(String),
}

use thiserror::Error;

/// Classifier failures.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ClassifierError {
    #[error("classification failed: {0}")]
    Failed(String),

    #[error("classification timed out")]
    Timeout,
}

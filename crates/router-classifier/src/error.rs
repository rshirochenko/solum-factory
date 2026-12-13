use thiserror::Error;

/// Classifier failures.
#[derive(Debug, Error)]
pub enum ClassifierError {
    #[error("classification failed: {0}")]
    Failed(String),
}

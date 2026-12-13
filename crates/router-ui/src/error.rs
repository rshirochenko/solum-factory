use thiserror::Error;

/// UI rendering / asset errors.
#[derive(Debug, Error)]
pub enum UiError {
    #[error("ui error: {0}")]
    Failed(String),
}

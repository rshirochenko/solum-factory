use thiserror::Error;

/// Translation failures.
#[derive(Debug, Error)]
pub enum TranslateError {
    #[error("unsupported shape: {0}")]
    Unsupported(String),
}

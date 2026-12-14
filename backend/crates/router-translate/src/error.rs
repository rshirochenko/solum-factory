use thiserror::Error;

/// Translation failures.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum TranslateError {
    #[error("unsupported shape: {0}")]
    Unsupported(String),
    #[error("invalid json: {0}")]
    InvalidJson(String),
    #[error("missing field: {0}")]
    MissingField(String),
}

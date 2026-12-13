use thiserror::Error;

/// Errors raised by core routing domain operations.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("routing failed: {0}")]
    Route(String),

    #[error("invalid request: {0}")]
    InvalidRequest(String),
}

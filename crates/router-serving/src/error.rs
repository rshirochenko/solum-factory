use thiserror::Error;

/// Errors raised by the serving turn loop.
#[derive(Debug, Error)]
pub enum ServingError {
    #[error("serving failed: {0}")]
    Failed(String),
}

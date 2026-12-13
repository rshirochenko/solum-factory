use thiserror::Error;

/// SSE relay errors.
#[derive(Debug, Error)]
pub enum SseError {
    #[error("sse error: {0}")]
    Failed(String),
}

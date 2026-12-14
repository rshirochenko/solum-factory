use thiserror::Error;

/// SSE parse / translate / relay errors.
#[derive(Debug, Error)]
pub enum SseError {
    #[error("sse parse error: {0}")]
    Parse(String),

    #[error("sse translate error: {0}")]
    Translate(String),

    #[error("sse stream idle timeout after {0:?}")]
    IdleTimeout(std::time::Duration),

    #[error("sse upstream closed before terminal frame")]
    Incomplete,

    #[error("sse error: {0}")]
    Failed(String),
}

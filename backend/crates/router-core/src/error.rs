use thiserror::Error;

/// Errors raised by core routing domain operations.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("routing failed: {0}")]
    Route(String),

    #[error("invalid request: {0}")]
    InvalidRequest(String),

    #[error("session pin store: {0}")]
    SessionPin(String),

    #[error("catalog: {0}")]
    Catalog(String),
}

/// Strategy-layer routing failure (mirrors upstream router rejection cases).
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum RouteError {
    #[error("no eligible provider for request")]
    NoEligibleProvider,

    #[error("model allowlist leaves no eligible candidates")]
    AllowlistEmptiesPool,

    #[error("routing unavailable: {0}")]
    Unavailable(String),

    #[error("invalid routing knobs: {0}")]
    InvalidKnobs(String),
}

impl From<RouteError> for CoreError {
    fn from(value: RouteError) -> Self {
        CoreError::Route(value.to_string())
    }
}

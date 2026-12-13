use thiserror::Error;

/// Typed failures from upstream provider HTTP clients.
#[derive(Debug, Error)]
pub enum ProviderError {
    /// Request exceeded the configured timeout.
    #[error("provider request timed out")]
    Timeout,

    /// Upstream responded with HTTP 429.
    #[error("provider rate limited (retry_after={retry_after:?})")]
    RateLimited {
        retry_after: Option<u64>,
        body: String,
    },

    /// Upstream responded with HTTP 5xx.
    #[error("provider upstream error status={status}")]
    Upstream {
        status: u16,
        body: String,
    },

    /// Upstream rejected credentials (HTTP 401/403).
    #[error("provider auth error status={status}")]
    Auth {
        status: u16,
        body: String,
    },

    /// Transport / DNS / connection failure.
    #[error("provider network error: {0}")]
    Network(String),

    /// Provider client is not configured (missing key or unknown name).
    #[error("provider not configured: {0}")]
    NotConfigured(String),

    /// Operation is not supported by this client.
    #[error("provider operation unsupported: {0}")]
    Unsupported(String),

    /// Response body could not be decoded.
    #[error("provider invalid response: {0}")]
    InvalidResponse(String),

    /// Non-success upstream status that is not auth/rate-limit/5xx.
    #[error("provider request failed status={status}")]
    RequestFailed {
        status: u16,
        body: String,
    },
}

impl ProviderError {
    /// Map an HTTP status + body into a typed [`ProviderError`].
    pub fn from_status(status: u16, body: String, retry_after: Option<u64>) -> Self {
        match status {
            401 | 403 => Self::Auth { status, body },
            429 => Self::RateLimited { retry_after, body },
            500..=599 => Self::Upstream { status, body },
            _ => Self::RequestFailed { status, body },
        }
    }
}

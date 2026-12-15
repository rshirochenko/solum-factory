use thiserror::Error;

use crate::codex_reject::codex_oauth_credential_rejected;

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
    Upstream { status: u16, body: String },

    /// Upstream rejected credentials (HTTP 401, or Codex credential/quota 403).
    #[error("provider auth error status={status}")]
    Auth { status: u16, body: String },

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
    ///
    /// OpenAI/Codex policy 403s (`invalid_request_error`, …) land here so they
    /// stay off the credential-recovery path (upstream `5f3da0c`).
    #[error("provider request failed status={status}")]
    RequestFailed { status: u16, body: String },
}

impl ProviderError {
    /// Map an HTTP status + body into a typed [`ProviderError`].
    ///
    /// Treats every 401/403 as [`ProviderError::Auth`]. Prefer
    /// [`ProviderError::from_openai_status`] for OpenAI/Codex so policy 403s
    /// are not mis-labeled as credential refusals.
    pub fn from_status(status: u16, body: String, retry_after: Option<u64>) -> Self {
        match status {
            401 | 403 => Self::Auth { status, body },
            429 => Self::RateLimited { retry_after, body },
            500..=599 => Self::Upstream { status, body },
            _ => Self::RequestFailed { status, body },
        }
    }

    /// Map an OpenAI/Codex upstream status using the Codex credential classifier.
    ///
    /// HTTP 403 bodies that are not credential/quota refusals become
    /// [`ProviderError::RequestFailed`] instead of [`ProviderError::Auth`].
    pub fn from_openai_status(status: u16, body: String, retry_after: Option<u64>) -> Self {
        match status {
            401 => Self::Auth { status, body },
            403 if codex_oauth_credential_rejected(status, &body) => Self::Auth { status, body },
            403 => Self::RequestFailed { status, body },
            429 => Self::RateLimited { retry_after, body },
            500..=599 => Self::Upstream { status, body },
            _ => Self::RequestFailed { status, body },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_policy_403_is_request_failed() {
        let err = ProviderError::from_openai_status(
            403,
            r#"{"error":{"type":"invalid_request_error","message":"model not allowed"}}"#.into(),
            None,
        );
        assert!(matches!(
            err,
            ProviderError::RequestFailed { status: 403, .. }
        ));
    }

    #[test]
    fn openai_quota_403_is_auth() {
        let err = ProviderError::from_openai_status(
            403,
            r#"{"error":{"type":"insufficient_quota"}}"#.into(),
            None,
        );
        assert!(matches!(err, ProviderError::Auth { status: 403, .. }));
    }

    #[test]
    fn coarse_from_status_still_maps_all_403_to_auth() {
        let err = ProviderError::from_status(
            403,
            r#"{"error":{"type":"invalid_request_error"}}"#.into(),
            None,
        );
        assert!(matches!(err, ProviderError::Auth { status: 403, .. }));
    }
}

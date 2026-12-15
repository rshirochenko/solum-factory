//! Codex credential-recovery gate for the serving turn loop.
//!
//! Model failover still treats bare 401/403 as non-retryable. Credential
//! recovery (marking a login refused / buying the turn on another key) must use
//! [`codex_oauth_credential_rejected`] so policy 403s stay off that path
//! (upstream `5f3da0c`). Solum has no subscription-pool SaaS; this port is the
//! classifier + AttemptError helper only.

use router_providers::codex_oauth_credential_rejected;

use crate::failover::AttemptError;

pub use router_providers::{
    codex_oauth_credential_rejected as is_codex_credential_refusal, is_codex_quota_error_type,
    CODEX_QUOTA_ERROR_TYPES,
};

/// True when a dispatch failure should count as a Codex credential refusal.
///
/// Distinct from [`crate::failover::FailoverPolicy::classify_error`]: model
/// failover remains non-retryable for any 403, while credential recovery only
/// fires for authentic credential/quota refusals.
pub fn attempt_is_codex_credential_refusal(error: &AttemptError) -> bool {
    match error {
        AttemptError::Status { status, message } => {
            codex_oauth_credential_rejected(*status, message)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::failover::AttemptError;

    #[test]
    fn policy_403_is_not_credential_refusal() {
        let err = AttemptError::from_status(
            403,
            r#"{"error":{"type":"invalid_request_error","message":"model not allowed for this account"}}"#,
        );
        assert!(!attempt_is_codex_credential_refusal(&err));
    }

    #[test]
    fn permission_403_is_credential_refusal() {
        let err = AttemptError::from_status(
            403,
            r#"{"error":{"type":"permission_error","message":"OAuth not allowed"}}"#,
        );
        assert!(attempt_is_codex_credential_refusal(&err));
    }

    #[test]
    fn auth_401_is_credential_refusal() {
        let err = AttemptError::from_status(401, "bad key");
        assert!(attempt_is_codex_credential_refusal(&err));
    }

    #[test]
    fn network_errors_are_not_credential_refusal() {
        let err = AttemptError::Network("dial tcp".into());
        assert!(!attempt_is_codex_credential_refusal(&err));
    }
}

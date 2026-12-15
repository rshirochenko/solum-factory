//! Codex credential-rejection classifier (upstream `5f3da0c` / #3231).
//!
//! Codex recovery must not treat every HTTP 403 as a refused OAuth token. A
//! policy 403 (for example `invalid_request_error` when the account may not use
//! a model) must stay off the credential-recovery path so the turn is not
//! retried on a paid key that fails the same way.
//!
//! Solum mirrors the Codex ingress only — no subscription-pool / OAuth SaaS.

use serde::Deserialize;

/// Upstream `error.type` values that still count as credential/quota refusal.
pub const CODEX_QUOTA_ERROR_TYPES: &[&str] = &["usage_limit_reached", "insufficient_quota"];

#[derive(Debug, Deserialize)]
struct ErrorEnvelope {
    error: Option<ErrorBody>,
}

#[derive(Debug, Deserialize)]
struct ErrorBody {
    #[serde(rename = "type")]
    error_type: Option<String>,
}

fn parse_error_type(body: &str) -> Option<String> {
    let env: ErrorEnvelope = serde_json::from_str(body).ok()?;
    env.error?.error_type.filter(|t| !t.is_empty())
}

/// True when a Codex/OpenAI upstream failure should count as a refused token
/// (credential recovery), matching upstream `CodexOAuthCredentialRejected`.
///
/// Rules:
/// - HTTP 401 → always refused
/// - HTTP 403 → refused when the envelope has no parseable `error.type`, when
///   the type is a known quota error, or when it is `authentication_error` /
///   `permission_error`
/// - Other statuses → not a refused token
/// - Policy 403s such as `invalid_request_error` → **not** refused
pub fn codex_oauth_credential_rejected(status: u16, body: &str) -> bool {
    if status == 401 {
        return true;
    }
    if status != 403 {
        return false;
    }
    match parse_error_type(body) {
        None => true,
        Some(error_type) if is_codex_quota_error_type(&error_type) => true,
        Some(error_type) => {
            error_type == "authentication_error" || error_type == "permission_error"
        }
    }
}

/// True when `error_type` is a Codex quota exhaustion type.
pub fn is_codex_quota_error_type(error_type: &str) -> bool {
    CODEX_QUOTA_ERROR_TYPES.contains(&error_type)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_matches_upstream_codex_oauth_credential_rejected() {
        let cases: &[(&str, u16, &str, bool)] = &[
            ("401 with no body is a refused token", 401, "", true),
            (
                "403 permission_error is a refused token",
                403,
                r#"{"error":{"type":"permission_error","message":"OAuth not allowed"}}"#,
                true,
            ),
            (
                "403 authentication_error is a refused token",
                403,
                r#"{"error":{"type":"authentication_error","message":"expired"}}"#,
                true,
            ),
            (
                "403 usage limit keeps the recovery path",
                403,
                r#"{"error":{"type":"usage_limit_reached"}}"#,
                true,
            ),
            (
                "403 insufficient quota keeps the recovery path",
                403,
                r#"{"error":{"type":"insufficient_quota"}}"#,
                true,
            ),
            (
                "403 invalid_request_error is not a refused token",
                403,
                r#"{"error":{"type":"invalid_request_error","message":"model not allowed for this account"}}"#,
                false,
            ),
            (
                "403 with an unparseable body stays a refused token",
                403,
                "not json",
                true,
            ),
            (
                "403 without an error type stays a refused token",
                403,
                r#"{"error":{"message":"forbidden"}}"#,
                true,
            ),
            ("400 is not a refused token", 400, "", false),
        ];

        for (name, status, body, want) in cases {
            assert_eq!(
                codex_oauth_credential_rejected(*status, body),
                *want,
                "{name}"
            );
        }
    }

    #[test]
    fn quota_types_are_pinned() {
        assert!(is_codex_quota_error_type("usage_limit_reached"));
        assert!(is_codex_quota_error_type("insufficient_quota"));
        assert!(!is_codex_quota_error_type("invalid_request_error"));
    }
}

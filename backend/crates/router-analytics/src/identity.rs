//! Identity hashing and secret redaction helpers.

use sha2::{Digest, Sha256};

/// `distinct_id` used when no API key / tenant id is available.
pub const ANONYMOUS_DISTINCT_ID: &str = "anonymous";

/// SHA-256 hex of a raw API key or tenant id for use as PostHog `distinct_id`.
///
/// Empty input → [`ANONYMOUS_DISTINCT_ID`] (never hash empty as a tenant).
#[must_use]
pub fn hash_distinct_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ANONYMOUS_DISTINCT_ID.to_string();
    }
    let digest = Sha256::digest(trimmed.as_bytes());
    hex::encode(digest)
}

/// Return true when `haystack` appears to contain a secret-looking token that
/// must never appear in analytics payloads.
#[must_use]
pub fn looks_like_secret(haystack: &str) -> bool {
    let lower = haystack.to_ascii_lowercase();
    if lower.contains("sk-") || lower.contains("rk_") || lower.contains("ra_") {
        return true;
    }
    if lower.contains("authorization") && lower.contains("bearer ") {
        return true;
    }
    false
}

/// Scrub known secret prefixes from a debug string (defense in depth for logs).
#[must_use]
pub fn redact_secrets(input: &str) -> String {
    let mut out = input.to_string();
    // Longer prefixes first so `sk-ant-` wins over `sk-`.
    for prefix in ["sk-ant-", "sk-", "rk_", "ra_"] {
        let mut start = 0;
        while let Some(rel) = out[start..].find(prefix) {
            let idx = start + rel;
            let rest = &out[idx + prefix.len()..];
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                .unwrap_or(rest.len());
            let replace_to = idx + prefix.len() + end;
            // Marker must not contain the original prefix (avoids infinite replace).
            out.replace_range(idx..replace_to, "[REDACTED_SECRET]");
            start = idx + "[REDACTED_SECRET]".len();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_hashes_to_anonymous() {
        assert_eq!(hash_distinct_id(""), ANONYMOUS_DISTINCT_ID);
        assert_eq!(hash_distinct_id("   "), ANONYMOUS_DISTINCT_ID);
    }

    #[test]
    fn raw_key_never_equals_hash() {
        let raw = "rk_test_secret_value_do_not_leak";
        let hashed = hash_distinct_id(raw);
        assert_ne!(hashed, raw);
        assert_eq!(hashed.len(), 64);
        assert!(!hashed.contains("rk_"));
    }

    #[test]
    fn redact_strips_routing_keys() {
        let raw = "Bearer rk_live_abc123XYZ and sk-openai-secret";
        let redacted = redact_secrets(raw);
        assert!(!redacted.contains("rk_live_abc123XYZ"));
        assert!(!redacted.contains("sk-openai-secret"));
        assert_eq!(redacted.matches("[REDACTED_SECRET]").count(), 2);
    }

    #[test]
    fn looks_like_secret_detects_keys() {
        assert!(looks_like_secret("prefix rk_abc suffix"));
        assert!(looks_like_secret("Authorization: Bearer sk-test"));
        assert!(!looks_like_secret("model=gpt-4.1-mini latency_ms=12"));
    }
}

//! Inbound rate-limit decision helpers for the Cloudflare Worker surface.
//!
//! The Workers Rate Limiting binding enforces the counters; this module owns
//! key composition, config parsing, and allow/reject decisions so they can be
//! unit-tested on native targets without wasm `Env`.

/// Default period (seconds) mirrored in wrangler `ratelimits[].simple.period`.
pub const DEFAULT_PERIOD_SECONDS: u64 = 60;
/// Default per-API-key allowance per period (wrangler `RATE_LIMITER_KEY`).
pub const DEFAULT_PER_KEY_LIMIT: u32 = 60;
/// Default per-IP allowance per period (wrangler `RATE_LIMITER_IP`).
pub const DEFAULT_PER_IP_LIMIT: u32 = 120;

/// Binding names declared in `backend/wrangler.jsonc`.
pub const BINDING_KEY: &str = "RATE_LIMITER_KEY";
pub const BINDING_IP: &str = "RATE_LIMITER_IP";

/// Worker vars that document / drive Retry-After (limits themselves live in the
/// Rate Limiting bindings; keep vars in sync when tuning).
pub const VAR_PERIOD_SECONDS: &str = "RATE_LIMIT_PERIOD_SECONDS";
pub const VAR_PER_KEY: &str = "RATE_LIMIT_PER_KEY";
pub const VAR_PER_IP: &str = "RATE_LIMIT_PER_IP";

/// Which dimension exhausted the allowance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateLimitDimension {
    ApiKey,
    ClientIp,
}

impl RateLimitDimension {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApiKey => "api_key",
            Self::ClientIp => "client_ip",
        }
    }
}

/// Outcome of combining per-key and per-IP limiter results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RateLimitDecision {
    Allow,
    Reject {
        dimension: RateLimitDimension,
        retry_after_seconds: u64,
    },
}

/// Parsed Worker vars (sane defaults when unset / unparsable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateLimitConfig {
    pub period_seconds: u64,
    pub per_key_limit: u32,
    pub per_ip_limit: u32,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            period_seconds: DEFAULT_PERIOD_SECONDS,
            per_key_limit: DEFAULT_PER_KEY_LIMIT,
            per_ip_limit: DEFAULT_PER_IP_LIMIT,
        }
    }
}

impl RateLimitConfig {
    /// Parse optional string vars; invalid / empty values fall back to defaults.
    pub fn from_vars(period: Option<&str>, per_key: Option<&str>, per_ip: Option<&str>) -> Self {
        let mut cfg = Self::default();
        if let Some(v) = parse_u64(period) {
            // Cloudflare only supports 10 or 60; clamp unknowns to default.
            cfg.period_seconds = match v {
                10 | 60 => v,
                _ => DEFAULT_PERIOD_SECONDS,
            };
        }
        if let Some(v) = parse_u32(per_key) {
            cfg.per_key_limit = v.max(1);
        }
        if let Some(v) = parse_u32(per_ip) {
            cfg.per_ip_limit = v.max(1);
        }
        cfg
    }
}

fn parse_u64(raw: Option<&str>) -> Option<u64> {
    raw?.trim().parse().ok()
}

fn parse_u32(raw: Option<&str>) -> Option<u32> {
    raw?.trim().parse().ok()
}

/// Non-cryptographic fingerprint so rate-limit keys never store the raw secret.
pub fn fingerprint_api_key(api_key: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in api_key.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("k:{h:016x}:{}", api_key.len())
}

/// Compose the Cloudflare Rate Limiting `key` for a dimension.
pub fn rate_limit_key(dimension: RateLimitDimension, value: &str) -> String {
    match dimension {
        RateLimitDimension::ApiKey => fingerprint_api_key(value),
        RateLimitDimension::ClientIp => {
            let ip = value.trim();
            if ip.is_empty() {
                "ip:unknown".to_string()
            } else {
                format!("ip:{ip}")
            }
        }
    }
}

/// Combine independent per-key / per-IP outcomes (both must succeed).
///
/// Prefer reporting the API-key dimension when both reject so leaked-key
/// abuse is the primary signal in logs.
pub fn decide(key_success: bool, ip_success: bool, retry_after_seconds: u64) -> RateLimitDecision {
    if !key_success {
        return RateLimitDecision::Reject {
            dimension: RateLimitDimension::ApiKey,
            retry_after_seconds,
        };
    }
    if !ip_success {
        return RateLimitDecision::Reject {
            dimension: RateLimitDimension::ClientIp,
            retry_after_seconds,
        };
    }
    RateLimitDecision::Allow
}

/// Credential that actually matched `expected` (same order as Worker auth).
///
/// Prefer matching Bearer, then matching `x-api-key`. Never return a non-matching
/// Bearer when auth succeeded via `x-api-key` — that would let an attacker rotate
/// garbage `Authorization` values and bypass the per-key limiter.
pub fn authenticated_credential(
    authorization: Option<&str>,
    x_api_key: Option<&str>,
    expected: &str,
) -> Option<String> {
    if expected.is_empty() {
        return None;
    }
    if let Some(auth) = authorization {
        let bearer = auth
            .strip_prefix("Bearer ")
            .or_else(|| auth.strip_prefix("bearer "))
            .unwrap_or("")
            .trim();
        if bearer == expected {
            return Some(expected.to_string());
        }
    }
    let key = x_api_key.unwrap_or("").trim();
    if key == expected {
        Some(expected.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_wrangler_sane_values() {
        let cfg = RateLimitConfig::default();
        assert_eq!(cfg.period_seconds, 60);
        assert_eq!(cfg.per_key_limit, 60);
        assert_eq!(cfg.per_ip_limit, 120);
    }

    #[test]
    fn from_vars_parses_and_falls_back() {
        let cfg = RateLimitConfig::from_vars(Some("10"), Some("30"), Some("90"));
        assert_eq!(cfg.period_seconds, 10);
        assert_eq!(cfg.per_key_limit, 30);
        assert_eq!(cfg.per_ip_limit, 90);

        let bad = RateLimitConfig::from_vars(Some("45"), Some("nope"), None);
        assert_eq!(bad.period_seconds, DEFAULT_PERIOD_SECONDS);
        assert_eq!(bad.per_key_limit, DEFAULT_PER_KEY_LIMIT);
        assert_eq!(bad.per_ip_limit, DEFAULT_PER_IP_LIMIT);
    }

    #[test]
    fn fingerprint_is_stable_and_hides_raw_secret() {
        let a = fingerprint_api_key("rk_test_secret_value");
        let b = fingerprint_api_key("rk_test_secret_value");
        assert_eq!(a, b);
        assert!(!a.contains("rk_test_secret_value"));
        assert!(a.starts_with("k:"));
        assert_ne!(
            fingerprint_api_key("rk_test_secret_value"),
            fingerprint_api_key("rk_other")
        );
    }

    #[test]
    fn rate_limit_key_formats_dimensions() {
        assert_eq!(
            rate_limit_key(RateLimitDimension::ClientIp, "1.2.3.4"),
            "ip:1.2.3.4"
        );
        assert_eq!(
            rate_limit_key(RateLimitDimension::ClientIp, "  "),
            "ip:unknown"
        );
        assert!(rate_limit_key(RateLimitDimension::ApiKey, "abc").starts_with("k:"));
    }

    #[test]
    fn decide_allows_when_both_ok() {
        assert_eq!(decide(true, true, 60), RateLimitDecision::Allow);
    }

    #[test]
    fn decide_rejects_key_before_ip() {
        assert_eq!(
            decide(false, false, 60),
            RateLimitDecision::Reject {
                dimension: RateLimitDimension::ApiKey,
                retry_after_seconds: 60,
            }
        );
        assert_eq!(
            decide(true, false, 10),
            RateLimitDecision::Reject {
                dimension: RateLimitDimension::ClientIp,
                retry_after_seconds: 10,
            }
        );
    }

    #[test]
    fn authenticated_credential_matches_verify_order() {
        assert_eq!(
            authenticated_credential(Some("Bearer secret"), Some("other"), "secret"),
            Some("secret".into())
        );
        assert_eq!(
            authenticated_credential(Some("bearer secret"), None, "secret"),
            Some("secret".into())
        );
        assert_eq!(
            authenticated_credential(None, Some("secret"), "secret"),
            Some("secret".into())
        );
        // Dual-header bypass regression: garbage Bearer + valid x-api-key must
        // still bucket under the real key (not the rotating garbage).
        assert_eq!(
            authenticated_credential(Some("Bearer garbage-rotating"), Some("secret"), "secret"),
            Some("secret".into())
        );
        assert_eq!(
            authenticated_credential(Some("Bearer garbage"), Some("nope"), "secret"),
            None
        );
        assert_eq!(authenticated_credential(None, None, "secret"), None);
        assert_eq!(
            authenticated_credential(Some("Bearer secret"), None, ""),
            None
        );
    }

    #[test]
    fn dimension_labels_are_stable_for_observability() {
        assert_eq!(RateLimitDimension::ApiKey.as_str(), "api_key");
        assert_eq!(RateLimitDimension::ClientIp.as_str(), "client_ip");
    }
}

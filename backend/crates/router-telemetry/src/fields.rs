//! Canonical structured log field names for Workers Observability / JSON stdout.
//!
//! Keep this module the single source of truth so native (`tracing-subscriber`
//! JSON) and Worker (`console_log!` JSON lines) never drift. Only low-cardinality
//! identifiers and metrics belong here — never raw API keys, prompts, or
//! completions.

/// Stable event name for a completed HTTP / Worker request.
pub const EVENT_REQUEST: &str = "request";

/// Field: correlation id for one request (UUID or Worker-generated).
pub const REQUEST_ID: &str = "request_id";

/// Field: HTTP route path (e.g. `/v1/route`), not the full URL.
pub const ROUTE: &str = "route";

/// Field: selected model id (catalog id, low cardinality).
pub const MODEL: &str = "model";

/// Field: selected upstream provider name (`openai`, `anthropic`, …).
pub const PROVIDER: &str = "provider";

/// Field: HTTP status code (or Worker status).
pub const STATUS: &str = "status";

/// Field: end-to-end latency in milliseconds.
pub const LATENCY_MS: &str = "latency_ms";

/// Field: whether failover ran for this request.
pub const FAILOVER: &str = "failover";

/// Field: whether the response was streamed (SSE).
pub const STREAM: &str = "stream";

/// Envelope key for the log event name (`request`, `invariant_violation`, …).
pub const EVENT: &str = "event";

/// Envelope key for the human-readable message (no secrets).
pub const MESSAGE: &str = "message";

/// Envelope key for the tracing level (`INFO`, `WARN`, `ERROR`, …).
pub const LEVEL: &str = "level";

/// All canonical request-completion field names (for tests / schema checks).
pub const REQUEST_FIELD_NAMES: &[&str] = &[
    REQUEST_ID, ROUTE, MODEL, PROVIDER, STATUS, LATENCY_MS, FAILOVER, STREAM,
];

/// Exact field names that must never appear in structured logs (case-insensitive,
/// `-`/`_` normalized). Metric names like `prompt_tokens` are intentionally
/// allowed — only raw prompt/completion/message bodies are blocked.
const FORBIDDEN_EXACT: &[&str] = &[
    "authorization",
    "api_key",
    "apikey",
    "x_api_key",
    "openai_api_key",
    "anthropic_api_key",
    "router_api_key",
    "password",
    "secret",
    "token",
    "bearer",
    "prompt",
    "completion",
    "messages",
    "content",
    "body",
    "raw_key",
    "byok",
    "byok_key",
    "cookie",
    "cookies",
    "private_key",
    "access_token",
    "session_token",
    "refresh_token",
    "system_prompt",
    "user_prompt",
    "request_body",
    "response_body",
    "message_content",
];

/// Substrings that always mark a field as secret-bearing.
const FORBIDDEN_SUBSTRINGS: &[&str] = &[
    "api_key",
    "apikey",
    "authorization",
    "password",
    "secret",
    "byok",
    "private_key",
    "access_token",
    "session_token",
    "refresh_token",
];

/// Safe metric / status field names that contain otherwise-forbidden tokens.
const ALLOWED_EXACT: &[&str] = &[
    "prompt_tokens",
    "completion_tokens",
    "input_tokens",
    "output_tokens",
    "content_type",
    "status",
    "status_class",
    "status_code",
];

/// Body-ish tokens: forbid as exact name, prefix (`foo_`), suffix (`_foo`), or
/// infix (`_foo_`), unless the whole name is in [`ALLOWED_EXACT`].
const BODY_TOKENS: &[&str] = &[
    "prompt",
    "completion",
    "messages",
    "content",
    "body",
    "cookie",
    "token",
];

/// Returns true when `name` must not be logged (secrets / prompt bodies).
#[must_use]
pub fn is_forbidden_field(name: &str) -> bool {
    let normalized = name.trim().to_ascii_lowercase().replace('-', "_");
    if normalized.is_empty() {
        return true;
    }
    if ALLOWED_EXACT.iter().any(|ok| normalized == *ok) {
        return false;
    }
    if FORBIDDEN_EXACT.iter().any(|bad| normalized == *bad) {
        return true;
    }
    if FORBIDDEN_SUBSTRINGS
        .iter()
        .any(|bad| normalized.contains(bad))
    {
        return true;
    }
    BODY_TOKENS
        .iter()
        .any(|token| field_has_token(&normalized, token))
}

fn field_has_token(normalized: &str, token: &str) -> bool {
    if normalized == token {
        return true;
    }
    // `*_token` / `token_*` but not `*_tokens` (metric counts).
    if token == "token" {
        if normalized.ends_with("_tokens") {
            return false;
        }
        return normalized.ends_with("_token")
            || normalized.starts_with("token_")
            || normalized.contains("_token_");
    }
    normalized.starts_with(&format!("{token}_"))
        || normalized.ends_with(&format!("_{token}"))
        || normalized.contains(&format!("_{token}_"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_field_names_are_stable() {
        assert_eq!(REQUEST_ID, "request_id");
        assert_eq!(ROUTE, "route");
        assert_eq!(MODEL, "model");
        assert_eq!(PROVIDER, "provider");
        assert_eq!(STATUS, "status");
        assert_eq!(LATENCY_MS, "latency_ms");
        assert_eq!(FAILOVER, "failover");
        assert_eq!(STREAM, "stream");
        assert_eq!(EVENT_REQUEST, "request");
        assert_eq!(REQUEST_FIELD_NAMES.len(), 8);
    }

    #[test]
    fn forbidden_fields_cover_secrets_and_bodies() {
        assert!(is_forbidden_field("api_key"));
        assert!(is_forbidden_field("Authorization"));
        assert!(is_forbidden_field("x-api-key"));
        assert!(is_forbidden_field("prompt"));
        assert!(is_forbidden_field("messages"));
        assert!(is_forbidden_field("completion"));
        assert!(is_forbidden_field("byok_key"));
        assert!(is_forbidden_field("openai_api_key"));
        assert!(is_forbidden_field(""));
        assert!(is_forbidden_field("  "));
        assert!(is_forbidden_field("system_prompt"));
        assert!(is_forbidden_field("user_prompt"));
        assert!(is_forbidden_field("request_body"));
        assert!(is_forbidden_field("response_body"));
        assert!(is_forbidden_field("message_content"));
        assert!(is_forbidden_field("access_token"));
        assert!(is_forbidden_field("session_token"));
        assert!(is_forbidden_field("cookie"));
        assert!(is_forbidden_field("private_key"));
    }

    #[test]
    fn canonical_fields_are_allowed() {
        for name in REQUEST_FIELD_NAMES {
            assert!(!is_forbidden_field(name), "{name} must be allowed");
        }
        assert!(!is_forbidden_field(EVENT));
        assert!(!is_forbidden_field(MESSAGE));
        assert!(!is_forbidden_field(LEVEL));
        assert!(!is_forbidden_field("status_class"));
        assert!(!is_forbidden_field("prompt_tokens")); // metric name, not body
        assert!(!is_forbidden_field("completion_tokens"));
        assert!(!is_forbidden_field("content_type"));
    }

    #[test]
    fn body_token_patterns_and_token_suffix_rules() {
        // Goes through field_has_token (not only FORBIDDEN_EXACT).
        assert!(is_forbidden_field("foo_prompt"));
        assert!(is_forbidden_field("prompt_foo"));
        assert!(is_forbidden_field("x_prompt_y"));
        assert!(is_forbidden_field("auth_token"));
        assert!(is_forbidden_field("token_header"));
        assert!(is_forbidden_field("pre_token_post"));
        assert!(!is_forbidden_field("auth_tokens"));
        assert!(!field_has_token("auth_tokens", "token"));
        assert!(field_has_token("auth_token", "token"));
        assert!(field_has_token("token_header", "token"));
        assert!(!field_has_token("auth_tokens", "token"));
        assert!(field_has_token("foo_prompt", "prompt"));
        assert!(!field_has_token("status", "prompt"));
    }
}

//! Structured warn/error log lines for Cloudflare Workers Observability.
//!
//! Emits low-cardinality JSON (no secrets, prompts, or completions) so Workers
//! Logs / the log-errors-to-issues routine can filter on fields. Field names
//! stay aligned with the broader telemetry plan (#57); this module only covers
//! warn/error emission from the Worker edge.

use serde::Serialize;
use serde_json::{json, Value};

/// Levels that Workers Issues / Monitors treat as actionable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObsLevel {
    Warn,
    Error,
}

impl ObsLevel {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }
}

/// One structured observability event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ObsEvent<'a> {
    pub level: &'a str,
    pub event: &'a str,
    pub request_id: &'a str,
    pub route: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<&'a str>,
    pub status: u16,
}

impl<'a> ObsEvent<'a> {
    /// Build a warn/error event with the required query fields.
    #[must_use]
    pub fn new(
        level: ObsLevel,
        event: &'a str,
        request_id: &'a str,
        route: &'a str,
        status: u16,
        provider: Option<&'a str>,
    ) -> Self {
        Self {
            level: level.as_str(),
            event,
            request_id,
            route,
            provider,
            status,
        }
    }

    /// Serialize to a single JSON object (Workers Logs indexes object keys).
    #[must_use]
    pub fn to_json_value(&self) -> Value {
        json!({
            "level": self.level,
            "event": self.event,
            "request_id": self.request_id,
            "route": self.route,
            "provider": self.provider,
            "status": self.status,
        })
    }

    /// Compact JSON line for `console_*!` / stdout.
    #[must_use]
    pub fn to_json_line(&self) -> String {
        self.to_json_value().to_string()
    }
}

/// Max chars kept from a client-supplied `x-request-id` (cardinality / noise bound).
pub const MAX_REQUEST_ID_CHARS: usize = 128;

/// Prefer Cloudflare `cf-ray`, then caller `x-request-id`, else a stable placeholder.
#[must_use]
pub fn resolve_request_id(cf_ray: Option<&str>, x_request_id: Option<&str>) -> String {
    if let Some(ray) = cf_ray.map(str::trim).filter(|s| !s.is_empty()) {
        return ray.to_string();
    }
    if let Some(raw) = x_request_id.map(str::trim).filter(|s| !s.is_empty()) {
        let truncated: String = raw.chars().take(MAX_REQUEST_ID_CHARS).collect();
        return truncated;
    }
    "unknown".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_line_includes_required_fields() {
        let event = ObsEvent::new(
            ObsLevel::Error,
            "upstream_error",
            "ray-abc",
            "/v1/messages",
            502,
            Some("anthropic"),
        );
        let line = event.to_json_line();
        let parsed: Value = serde_json::from_str(&line).expect("json");
        assert_eq!(parsed["level"], "error");
        assert_eq!(parsed["event"], "upstream_error");
        assert_eq!(parsed["request_id"], "ray-abc");
        assert_eq!(parsed["route"], "/v1/messages");
        assert_eq!(parsed["provider"], "anthropic");
        assert_eq!(parsed["status"], 502);
    }

    #[test]
    fn omits_null_provider_key_when_absent_via_serde() {
        let event = ObsEvent::new(
            ObsLevel::Warn,
            "auth_reject",
            "req-1",
            "/v1/route",
            401,
            None,
        );
        let via_serde = serde_json::to_value(&event).expect("serde");
        assert!(via_serde.get("provider").is_none());
        // to_json_value keeps an explicit null so query filters stay consistent.
        assert!(event.to_json_value()["provider"].is_null());
    }

    #[test]
    fn request_id_prefers_cf_ray() {
        assert_eq!(
            resolve_request_id(Some("RAY123"), Some("client-id")),
            "RAY123"
        );
        assert_eq!(resolve_request_id(None, Some("client-id")), "client-id");
        assert_eq!(resolve_request_id(Some("  "), None), "unknown");
        assert_eq!(resolve_request_id(None, None), "unknown");
    }

    #[test]
    fn request_id_truncates_client_supplied() {
        let long = "a".repeat(MAX_REQUEST_ID_CHARS + 40);
        let got = resolve_request_id(None, Some(&long));
        assert_eq!(got.chars().count(), MAX_REQUEST_ID_CHARS);
    }

    #[test]
    fn no_secret_shaped_fields() {
        let line = ObsEvent::new(ObsLevel::Warn, "auth_reject", "ray", "/validate", 401, None)
            .to_json_line();
        for banned in ["api_key", "authorization", "password", "Bearer", "prompt"] {
            assert!(
                !line
                    .to_ascii_lowercase()
                    .contains(&banned.to_ascii_lowercase()),
                "banned token {banned:?} in {line}"
            );
        }
    }
}

//! Structured request-completion log events (Workers Observability JSON shape).
//!
//! Emit via [`emit_request_completed`] so native JSON subscribers and the Worker
//! console layer share the same field names. Never attach raw keys, prompts, or
//! completions. Use [`redact_log_object`] / [`request_log_json_with_extra`] when
//! merging untrusted extra fields.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};
use tracing::Level;

use crate::fields::{
    is_forbidden_field, EVENT, EVENT_REQUEST, FAILOVER, LATENCY_MS, LEVEL, MESSAGE, MODEL,
    PROVIDER, REQUEST_ID, ROUTE, STATUS, STREAM,
};

/// Low-cardinality request-completion record for structured logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestLog {
    pub request_id: String,
    pub route: String,
    pub model: String,
    pub provider: String,
    pub status: u16,
    pub latency_ms: u64,
    pub failover: bool,
    pub stream: bool,
}

impl RequestLog {
    /// Build a request log with owned string fields.
    #[must_use]
    #[allow(clippy::too_many_arguments)] // flat Workers Observability schema
    pub fn new(
        request_id: impl Into<String>,
        route: impl Into<String>,
        model: impl Into<String>,
        provider: impl Into<String>,
        status: u16,
        latency_ms: u64,
        failover: bool,
        stream: bool,
    ) -> Self {
        Self {
            request_id: request_id.into(),
            route: route.into(),
            model: model.into(),
            provider: provider.into(),
            status,
            latency_ms,
            failover,
            stream,
        }
    }

    /// JSON object with the canonical request-completion field set.
    ///
    /// Builds a fixed schema only — it does not accept arbitrary keys. Use
    /// [`redact_log_object`] when filtering untrusted maps.
    #[must_use]
    pub fn to_json_value(&self) -> Value {
        json!({
            EVENT: EVENT_REQUEST,
            LEVEL: "INFO",
            MESSAGE: "request completed",
            REQUEST_ID: self.request_id,
            ROUTE: self.route,
            MODEL: self.model,
            PROVIDER: self.provider,
            STATUS: self.status,
            LATENCY_MS: self.latency_ms,
            FAILOVER: self.failover,
            STREAM: self.stream,
        })
    }

    /// Single-line JSON for `console_log!` / stdout (Workers Observability indexes fields).
    #[must_use]
    pub fn to_json_line(&self) -> String {
        self.to_json_value().to_string()
    }
}

/// Strip forbidden keys from an arbitrary JSON object (redaction helper).
///
/// Allowed keys are kept as-is. Forbidden keys are removed; the function never
/// inserts placeholder secret values.
#[must_use]
pub fn redact_log_object(input: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for (key, value) in input {
        if is_forbidden_field(key) {
            continue;
        }
        out.insert(key.clone(), value.clone());
    }
    out
}

/// Merge extra low-cardinality fields into a request log JSON object, redacting
/// any forbidden keys from `extra`.
#[must_use]
pub fn request_log_json_with_extra(
    log: &RequestLog,
    extra: &BTreeMap<String, Value>,
) -> Map<String, Value> {
    let mut map = match log.to_json_value() {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    for (key, value) in extra {
        if is_forbidden_field(key) {
            continue;
        }
        map.insert(key.clone(), value.clone());
    }
    map
}

/// Prefer inbound correlation headers, else a fresh UUID.
///
/// Looks for `cf-ray`, then `x-request-id` (case-insensitive via exact names).
#[must_use]
pub fn resolve_request_id<'a>(cf_ray: Option<&'a str>, x_request_id: Option<&'a str>) -> String {
    cf_ray
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| x_request_id.map(str::trim).filter(|s| !s.is_empty()))
        .map(str::to_string)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
}

/// Emit a structured `tracing` event for a completed request.
///
/// Returns the same JSON line Workers Observability would index so callers and
/// tests can assert the payload even when `tracing::info!` is skipped by
/// cargo-mutants (`skip_calls`).
///
/// Field names match [`crate::fields`] so Workers Observability / JSON stdout stay aligned.
#[must_use]
pub fn emit_request_completed(log: &RequestLog) -> String {
    let line = log.to_json_line();
    tracing::info!(
        event = EVENT_REQUEST,
        request_id = %log.request_id,
        route = %log.route,
        model = %log.model,
        provider = %log.provider,
        status = log.status,
        latency_ms = log.latency_ms,
        failover = log.failover,
        stream = log.stream,
        "request completed"
    );
    line
}

/// Format a tracing level for JSON envelopes.
#[must_use]
pub fn level_label(level: Level) -> &'static str {
    match level {
        Level::ERROR => "ERROR",
        Level::WARN => "WARN",
        Level::INFO => "INFO",
        Level::DEBUG => "DEBUG",
        Level::TRACE => "TRACE",
    }
}

/// Whether this level should go to `console_error!` (vs `console_log!`) on Workers.
#[must_use]
pub fn level_is_error(level: Level) -> bool {
    matches!(level, Level::ERROR | Level::WARN)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::REQUEST_FIELD_NAMES;
    use serde_json::json;

    #[test]
    fn json_shape_includes_canonical_fields() {
        let log = RequestLog::new(
            "req-1",
            "/v1/route",
            "gpt-4.1-mini",
            "openai",
            200,
            12,
            false,
            false,
        );
        let value = log.to_json_value();
        let obj = value.as_object().expect("object");
        assert_eq!(obj.get(EVENT).and_then(Value::as_str), Some(EVENT_REQUEST));
        assert_eq!(obj.get(REQUEST_ID).and_then(Value::as_str), Some("req-1"));
        assert_eq!(obj.get(ROUTE).and_then(Value::as_str), Some("/v1/route"));
        assert_eq!(obj.get(MODEL).and_then(Value::as_str), Some("gpt-4.1-mini"));
        assert_eq!(obj.get(PROVIDER).and_then(Value::as_str), Some("openai"));
        assert_eq!(obj.get(STATUS).and_then(Value::as_u64), Some(200));
        assert_eq!(obj.get(LATENCY_MS).and_then(Value::as_u64), Some(12));
        assert_eq!(obj.get(FAILOVER).and_then(Value::as_bool), Some(false));
        assert_eq!(obj.get(STREAM).and_then(Value::as_bool), Some(false));
        for name in REQUEST_FIELD_NAMES {
            assert!(obj.contains_key(*name), "missing {name}");
        }
        let line = log.to_json_line();
        assert!(line.starts_with('{'));
        assert!(line.contains("\"request_id\":\"req-1\""));
        assert!(!line.contains('\n'));
    }

    #[test]
    fn redaction_strips_secrets_and_bodies() {
        let mut input = Map::new();
        input.insert(REQUEST_ID.to_string(), json!("abc"));
        input.insert("api_key".into(), json!("sk-secret"));
        input.insert("Authorization".into(), json!("Bearer sk-secret"));
        input.insert("prompt".into(), json!("tell me a secret"));
        input.insert("messages".into(), json!([{"role":"user","content":"hi"}]));
        input.insert("completion".into(), json!("hello"));
        input.insert("byok_key".into(), json!("raw-upstream-key"));
        input.insert("prompt_tokens".into(), json!(3));

        let redacted = redact_log_object(&input);
        assert_eq!(redacted.get(REQUEST_ID), Some(&json!("abc")));
        assert_eq!(redacted.get("prompt_tokens"), Some(&json!(3)));
        assert!(!redacted.contains_key("api_key"));
        assert!(!redacted.contains_key("Authorization"));
        assert!(!redacted.contains_key("prompt"));
        assert!(!redacted.contains_key("messages"));
        assert!(!redacted.contains_key("completion"));
        assert!(!redacted.contains_key("byok_key"));
        // Ensure secret values did not leak into any remaining string.
        let dump = Value::Object(redacted).to_string();
        assert!(!dump.contains("sk-secret"));
        assert!(!dump.contains("tell me a secret"));
        assert!(!dump.contains("raw-upstream-key"));
    }

    #[test]
    fn extra_fields_are_redacted_on_merge() {
        let log = RequestLog::new("r", "/healthz", "", "", 200, 1, false, false);
        let mut extra = BTreeMap::new();
        extra.insert("api_key".into(), json!("nope"));
        extra.insert("status_class".into(), json!("2xx"));
        let merged = request_log_json_with_extra(&log, &extra);
        assert!(!merged.contains_key("api_key"));
        assert_eq!(merged.get("status_class"), Some(&json!("2xx")));
    }

    #[test]
    fn level_helpers() {
        assert_eq!(level_label(Level::INFO), "INFO");
        assert_eq!(level_label(Level::ERROR), "ERROR");
        assert!(level_is_error(Level::ERROR));
        assert!(level_is_error(Level::WARN));
        assert!(!level_is_error(Level::INFO));
    }

    #[test]
    fn emit_returns_canonical_json_line() {
        let log = RequestLog::new("rid", "/v1/route", "m", "p", 200, 9, true, false);
        let line = emit_request_completed(&log);
        assert_eq!(line, log.to_json_line());
        assert!(line.contains("\"request_id\":\"rid\""));
        assert!(line.contains("\"failover\":true"));
        assert!(!line.is_empty());
    }

    #[test]
    fn resolve_request_id_prefers_cf_ray() {
        assert_eq!(
            resolve_request_id(Some("ray-1"), Some("x-2")),
            "ray-1".to_string()
        );
        assert_eq!(resolve_request_id(None, Some("x-2")), "x-2".to_string());
        let generated = resolve_request_id(None, Some("  "));
        assert!(!generated.is_empty());
        assert_ne!(generated, "  ");
    }
}

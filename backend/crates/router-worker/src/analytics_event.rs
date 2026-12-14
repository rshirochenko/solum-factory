//! Typed Workers Analytics Engine schema for per-request usage events.
//!
//! Field order is fixed so SQL `blobN` / `doubleN` aliases cannot drift.
//! Writes happen only on the wasm Worker surface; this module stays native-testable.

use sha2::{Digest, Sha256};

/// Wrangler `analytics_engine_datasets` binding name.
pub const ANALYTICS_BINDING: &str = "ROUTER_EVENTS";

/// Dataset name created on first write (SQL table for the SQL API).
pub const ANALYTICS_DATASET: &str = "router_events";

/// Index used when no API key / tenant id is present on the request.
pub const ANONYMOUS_TENANT_INDEX: &str = "anonymous";

/// Max Analytics Engine index length (Cloudflare limit: 96 bytes).
const INDEX_MAX_BYTES: usize = 96;

/// One completed-request usage event written to Analytics Engine.
///
/// Blobs (in order): model, provider, route, status class, failover, stream.
/// Doubles (in order): latency_ms, prompt_tokens, completion_tokens, cost_micros.
/// Index: hashed tenant / API-key id.
#[derive(Debug, Clone, PartialEq)]
pub struct RouterUsageEvent {
    pub model: String,
    pub provider: String,
    pub route: String,
    pub status_class: String,
    pub failover: bool,
    pub stream: bool,
    pub latency_ms: f64,
    pub prompt_tokens: f64,
    pub completion_tokens: f64,
    pub cost_micros: f64,
    /// Sampling / tenant key already hashed (or [`ANONYMOUS_TENANT_INDEX`]).
    pub tenant_index: String,
}

/// Ordered Analytics Engine payload derived from [`RouterUsageEvent`].
#[derive(Debug, Clone, PartialEq)]
pub struct AnalyticsEngineFields {
    pub index: String,
    /// blob1..blob6
    pub blobs: [String; 6],
    /// double1..double4
    pub doubles: [f64; 4],
}

impl RouterUsageEvent {
    /// Map HTTP status to a coarse class blob (`2xx`, `4xx`, …).
    pub fn status_class(status: u16) -> String {
        let hundred = status / 100;
        match hundred {
            1..=5 => format!("{hundred}xx"),
            _ => "0xx".to_string(),
        }
    }

    /// SHA-256 hex of the presented API key / tenant id (truncated to AE index limit).
    ///
    /// Empty input → [`ANONYMOUS_TENANT_INDEX`] (never hash empty as a tenant).
    pub fn hash_tenant_key(raw: &str) -> String {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return ANONYMOUS_TENANT_INDEX.to_string();
        }
        let digest = Sha256::digest(trimmed.as_bytes());
        let hex = hex::encode(digest);
        truncate_index(&hex)
    }

    /// Convert to ordered blobs / doubles / index for `writeDataPoint`.
    pub fn to_engine_fields(&self) -> AnalyticsEngineFields {
        AnalyticsEngineFields {
            index: truncate_index(&self.tenant_index),
            blobs: [
                self.model.clone(),
                self.provider.clone(),
                self.route.clone(),
                self.status_class.clone(),
                bool_yes_no(self.failover).to_string(),
                bool_yes_no(self.stream).to_string(),
            ],
            doubles: [
                self.latency_ms,
                self.prompt_tokens,
                self.completion_tokens,
                self.cost_micros,
            ],
        }
    }
}

fn bool_yes_no(v: bool) -> &'static str {
    if v {
        "yes"
    } else {
        "no"
    }
}

fn truncate_index(index: &str) -> String {
    if index.len() <= INDEX_MAX_BYTES {
        return index.to_string();
    }
    // Hex/ASCII: byte length == char length.
    index.chars().take(INDEX_MAX_BYTES).collect()
}

/// Mutable request-scoped fields handlers may enrich before the write.
#[derive(Debug, Clone, Default)]
pub struct UsageMeta {
    pub model: String,
    pub provider: String,
    pub route: String,
    pub failover: bool,
    pub stream: bool,
    pub prompt_tokens: f64,
    pub completion_tokens: f64,
    pub cost_micros: f64,
}

impl UsageMeta {
    pub fn to_event(&self, status: u16, latency_ms: f64, tenant_raw: &str) -> RouterUsageEvent {
        RouterUsageEvent {
            model: self.model.clone(),
            provider: self.provider.clone(),
            route: self.route.clone(),
            status_class: RouterUsageEvent::status_class(status),
            failover: self.failover,
            stream: self.stream,
            latency_ms,
            prompt_tokens: self.prompt_tokens,
            completion_tokens: self.completion_tokens,
            cost_micros: self.cost_micros,
            tenant_index: RouterUsageEvent::hash_tenant_key(tenant_raw),
        }
    }
}

/// Best-effort `(model, stream)` from an OpenAI/Anthropic-style JSON body.
///
/// Single parse so proxy hot paths do not build a `Value` tree twice.
pub fn model_and_stream_from_json_bytes(body: &[u8]) -> (String, bool) {
    #[derive(serde::Deserialize)]
    struct Head {
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        stream: Option<bool>,
    }
    let Ok(head) = serde_json::from_slice::<Head>(body) else {
        return (String::new(), false);
    };
    (
        head.model.unwrap_or_default().trim().to_string(),
        head.stream.unwrap_or(false),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binding_and_dataset_names_are_stable() {
        assert_eq!(ANALYTICS_BINDING, "ROUTER_EVENTS");
        assert_eq!(ANALYTICS_DATASET, "router_events");
    }

    #[test]
    fn status_class_mapping() {
        assert_eq!(RouterUsageEvent::status_class(200), "2xx");
        assert_eq!(RouterUsageEvent::status_class(204), "2xx");
        assert_eq!(RouterUsageEvent::status_class(301), "3xx");
        assert_eq!(RouterUsageEvent::status_class(404), "4xx");
        assert_eq!(RouterUsageEvent::status_class(503), "5xx");
        assert_eq!(RouterUsageEvent::status_class(99), "0xx");
    }

    #[test]
    fn empty_tenant_is_anonymous_not_hashed() {
        assert_eq!(
            RouterUsageEvent::hash_tenant_key(""),
            ANONYMOUS_TENANT_INDEX
        );
        assert_eq!(
            RouterUsageEvent::hash_tenant_key("   "),
            ANONYMOUS_TENANT_INDEX
        );
    }

    #[test]
    fn tenant_hash_is_stable_hex_and_bounded() {
        let a = RouterUsageEvent::hash_tenant_key("rk_test_key");
        let b = RouterUsageEvent::hash_tenant_key("rk_test_key");
        assert_eq!(a, b);
        assert_ne!(a, ANONYMOUS_TENANT_INDEX);
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(a.len() <= INDEX_MAX_BYTES);
    }

    #[test]
    fn event_mapping_blob_and_double_order() {
        let event = RouterUsageEvent {
            model: "gpt-4.1-mini".into(),
            provider: "openai".into(),
            route: "/v1/chat/completions".into(),
            status_class: "2xx".into(),
            failover: true,
            stream: false,
            latency_ms: 42.5,
            prompt_tokens: 10.0,
            completion_tokens: 20.0,
            cost_micros: 1234.0,
            tenant_index: "abc123".into(),
        };
        let fields = event.to_engine_fields();
        assert_eq!(fields.index, "abc123");
        assert_eq!(
            fields.blobs,
            [
                "gpt-4.1-mini".to_string(),
                "openai".to_string(),
                "/v1/chat/completions".to_string(),
                "2xx".to_string(),
                "yes".to_string(),
                "no".to_string(),
            ]
        );
        assert_eq!(fields.doubles, [42.5, 10.0, 20.0, 1234.0]);
    }

    #[test]
    fn usage_meta_builds_event() {
        let meta = UsageMeta {
            model: "claude".into(),
            provider: "anthropic".into(),
            route: "/v1/messages".into(),
            failover: false,
            stream: true,
            prompt_tokens: 1.0,
            completion_tokens: 2.0,
            cost_micros: 3.0,
        };
        let event = meta.to_event(201, 9.0, "secret-key");
        assert_eq!(event.status_class, "2xx");
        assert_eq!(event.latency_ms, 9.0);
        assert!(event.stream);
        assert!(!event.failover);
        assert_eq!(
            event.tenant_index,
            RouterUsageEvent::hash_tenant_key("secret-key")
        );
        let fields = event.to_engine_fields();
        assert_eq!(fields.blobs[5], "yes");
        assert_eq!(fields.doubles[0], 9.0);
    }

    #[test]
    fn json_helpers_extract_model_and_stream() {
        let body = br#"{"model":"gpt-test","stream":true,"messages":[]}"#;
        assert_eq!(
            model_and_stream_from_json_bytes(body),
            ("gpt-test".to_string(), true)
        );
        assert_eq!(
            model_and_stream_from_json_bytes(b"not-json"),
            (String::new(), false)
        );
        assert_eq!(
            model_and_stream_from_json_bytes(b"{}"),
            (String::new(), false)
        );
    }
}

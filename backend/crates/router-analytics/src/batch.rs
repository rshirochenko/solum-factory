//! PostHog HTTP capture / batch payload builders (shared by native + Worker).

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Value};

use crate::events::AnalyticsEvent;
use crate::identity::looks_like_secret;

/// Relative path for single-event capture (`POST {host}/capture/`).
pub const CAPTURE_PATH: &str = "/capture/";

/// Relative path for batched capture (`POST {host}/batch/`).
pub const BATCH_PATH: &str = "/batch/";

/// One element of a PostHog batch `batch` array.
#[derive(Debug, Clone, Serialize)]
pub struct BatchEvent {
    pub event: String,
    pub distinct_id: String,
    pub properties: Value,
    pub timestamp: DateTime<Utc>,
}

impl BatchEvent {
    #[must_use]
    pub fn from_analytics(event: &AnalyticsEvent, timestamp: DateTime<Utc>) -> Self {
        Self {
            event: event.name.as_str().to_string(),
            distinct_id: event.distinct_id.clone(),
            properties: event.properties.clone(),
            timestamp,
        }
    }
}

/// Build a `/batch/` JSON body.
///
/// Returns `Err` when the payload would include secret-looking material.
pub fn build_batch_body(
    api_key: &str,
    events: &[AnalyticsEvent],
    timestamp: DateTime<Utc>,
) -> Result<Value, String> {
    let batch: Vec<BatchEvent> = events
        .iter()
        .map(|e| BatchEvent::from_analytics(e, timestamp))
        .collect();
    let body = json!({
        "api_key": api_key,
        "batch": batch,
    });
    assert_no_secrets(&body)?;
    Ok(body)
}

/// Build a single-event `/capture/` JSON body.
pub fn build_capture_body(
    api_key: &str,
    event: &AnalyticsEvent,
    timestamp: DateTime<Utc>,
) -> Result<Value, String> {
    let body = json!({
        "api_key": api_key,
        "event": event.name.as_str(),
        "distinct_id": event.distinct_id,
        "properties": event.properties,
        "timestamp": timestamp,
    });
    assert_no_secrets(&body)?;
    Ok(body)
}

/// Absolute URL for the batch endpoint.
#[must_use]
pub fn batch_url(host: &str) -> String {
    format!("{}{}", host.trim_end_matches('/'), BATCH_PATH)
}

/// Absolute URL for the capture endpoint.
#[must_use]
pub fn capture_url(host: &str) -> String {
    format!("{}{}", host.trim_end_matches('/'), CAPTURE_PATH)
}

fn assert_no_secrets(body: &Value) -> Result<(), String> {
    let rendered = body.to_string();
    // The PostHog project key itself is expected in `api_key` — strip that field
    // before scanning for product secrets (rk_/sk-/Bearer).
    let mut scrubbed = body.clone();
    if let Some(obj) = scrubbed.as_object_mut() {
        obj.remove("api_key");
    }
    let scan = scrubbed.to_string();
    if looks_like_secret(&scan) {
        return Err(format!(
            "refusing to send analytics payload with secret-looking material ({})",
            crate::identity::redact_secrets(&rendered)
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{AnalyticsEvent, RequestCompletedProps};
    use crate::identity::hash_distinct_id;

    #[test]
    fn batch_payload_shape() {
        let distinct = hash_distinct_id("rk_test_key");
        let event = AnalyticsEvent::request_completed(
            distinct.clone(),
            RequestCompletedProps {
                model: "gpt-4.1-mini".into(),
                provider: "openai".into(),
                status_class: "2xx".into(),
                stream: false,
                failover: false,
                latency_ms: 10,
                input_tokens: 1,
                output_tokens: 2,
                cost_micros: 100,
                route: None,
            },
        );
        let body = build_batch_body("phc_test", &[event], Utc::now()).unwrap();
        assert_eq!(body["api_key"], "phc_test");
        assert_eq!(body["batch"][0]["event"], "request_completed");
        assert_eq!(body["batch"][0]["distinct_id"], distinct);
        assert!(!body.to_string().contains("rk_test_key"));
    }

    #[test]
    fn rejects_raw_key_in_properties() {
        let event = AnalyticsEvent {
            name: crate::events::EventName::ApiKeyCreated,
            distinct_id: "anon".into(),
            properties: json!({ "raw": "rk_should_not_appear" }),
        };
        let err = build_capture_body("phc_test", &event, Utc::now()).unwrap_err();
        assert!(err.contains("secret-looking"));
    }
}

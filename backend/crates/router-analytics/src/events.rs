//! Typed PostHog event names and property structs.

use serde::{Deserialize, Serialize};

/// Canonical event names — keep in sync with `factory/docs/POSTHOG.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventName {
    RequestCompleted,
    FailoverTriggered,
    BudgetExceeded,
    ApiKeyCreated,
}

impl EventName {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RequestCompleted => "request_completed",
            Self::FailoverTriggered => "failover_triggered",
            Self::BudgetExceeded => "budget_exceeded",
            Self::ApiKeyCreated => "api_key_created",
        }
    }
}

impl std::fmt::Display for EventName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Properties for [`EventName::RequestCompleted`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestCompletedProps {
    pub model: String,
    pub provider: String,
    /// Coarse HTTP status class (`2xx`, `4xx`, …).
    pub status_class: String,
    pub stream: bool,
    pub failover: bool,
    pub latency_ms: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_micros: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
}

/// Properties for [`EventName::FailoverTriggered`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FailoverTriggeredProps {
    pub from_provider: String,
    pub from_model: String,
    pub to_provider: String,
    pub to_model: String,
    pub attempts: u32,
}

/// Properties for [`EventName::BudgetExceeded`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BudgetExceededProps {
    pub budget_micros: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_micros: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Properties for [`EventName::ApiKeyCreated`].
///
/// Never include the raw key — only scope / opaque key id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiKeyCreatedProps {
    pub scope: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
}

/// One analytics event ready for capture / batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnalyticsEvent {
    pub name: EventName,
    /// Hashed tenant / API-key identity (never raw).
    pub distinct_id: String,
    pub properties: serde_json::Value,
}

impl AnalyticsEvent {
    #[must_use]
    pub fn request_completed(distinct_id: impl Into<String>, props: RequestCompletedProps) -> Self {
        Self {
            name: EventName::RequestCompleted,
            distinct_id: distinct_id.into(),
            properties: serde_json::to_value(props).unwrap_or_else(|_| serde_json::json!({})),
        }
    }

    #[must_use]
    pub fn failover_triggered(
        distinct_id: impl Into<String>,
        props: FailoverTriggeredProps,
    ) -> Self {
        Self {
            name: EventName::FailoverTriggered,
            distinct_id: distinct_id.into(),
            properties: serde_json::to_value(props).unwrap_or_else(|_| serde_json::json!({})),
        }
    }

    #[must_use]
    pub fn budget_exceeded(distinct_id: impl Into<String>, props: BudgetExceededProps) -> Self {
        Self {
            name: EventName::BudgetExceeded,
            distinct_id: distinct_id.into(),
            properties: serde_json::to_value(props).unwrap_or_else(|_| serde_json::json!({})),
        }
    }

    #[must_use]
    pub fn api_key_created(distinct_id: impl Into<String>, props: ApiKeyCreatedProps) -> Self {
        Self {
            name: EventName::ApiKeyCreated,
            distinct_id: distinct_id.into(),
            properties: serde_json::to_value(props).unwrap_or_else(|_| serde_json::json!({})),
        }
    }
}

/// Map an HTTP status code to a coarse class blob (`2xx`, `4xx`, …).
#[must_use]
pub fn status_class(status: u16) -> String {
    let hundred = status / 100;
    match hundred {
        1..=5 => format!("{hundred}xx"),
        _ => "0xx".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_names_are_stable() {
        assert_eq!(EventName::RequestCompleted.as_str(), "request_completed");
        assert_eq!(EventName::FailoverTriggered.as_str(), "failover_triggered");
        assert_eq!(EventName::BudgetExceeded.as_str(), "budget_exceeded");
        assert_eq!(EventName::ApiKeyCreated.as_str(), "api_key_created");
    }

    #[test]
    fn status_class_buckets() {
        assert_eq!(status_class(200), "2xx");
        assert_eq!(status_class(429), "4xx");
        assert_eq!(status_class(503), "5xx");
        assert_eq!(status_class(0), "0xx");
    }

    #[test]
    fn request_completed_serializes_without_prompt_fields() {
        let event = AnalyticsEvent::request_completed(
            "abc",
            RequestCompletedProps {
                model: "gpt-4.1-mini".into(),
                provider: "openai".into(),
                status_class: "2xx".into(),
                stream: true,
                failover: false,
                latency_ms: 42,
                input_tokens: 10,
                output_tokens: 5,
                cost_micros: 1500,
                route: Some("/v1/chat/completions".into()),
            },
        );
        let json = serde_json::to_string(&event.properties).unwrap();
        assert!(!json.contains("\"prompt\""));
        assert!(!json.contains("\"messages\""));
        assert!(!json.contains("\"completion\""));
        assert!(!json.contains("rk_"));
        assert!(!json.contains("sk-"));
        assert!(json.contains("latency_ms"));
    }
}

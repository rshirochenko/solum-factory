//! Helpers for emitting PostHog product events from the HTTP surface.

use std::sync::Arc;

use router_analytics::{
    hash_distinct_id, status_class, AnalyticsEmitter, AnalyticsEvent, ApiKeyCreatedProps,
    BudgetExceededProps, FailoverTriggeredProps, RequestCompletedProps,
};
use router_auth::AuthContext;

/// Emit `request_completed` without awaiting network I/O.
pub fn emit_request_completed(
    analytics: &Arc<dyn AnalyticsEmitter>,
    distinct_raw: &str,
    props: RequestCompletedProps,
) {
    analytics.emit(AnalyticsEvent::request_completed(
        hash_distinct_id(distinct_raw),
        props,
    ));
}

/// Emit `request_completed` using the authenticated API key id as identity material.
pub fn emit_request_completed_for_auth(
    analytics: &Arc<dyn AnalyticsEmitter>,
    auth: &AuthContext,
    props: RequestCompletedProps,
) {
    emit_request_completed(analytics, &auth.api_key_id.to_string(), props);
}

/// Emit `failover_triggered`.
pub fn emit_failover_triggered(
    analytics: &Arc<dyn AnalyticsEmitter>,
    auth: &AuthContext,
    props: FailoverTriggeredProps,
) {
    analytics.emit(AnalyticsEvent::failover_triggered(
        hash_distinct_id(&auth.api_key_id.to_string()),
        props,
    ));
}

/// Emit `budget_exceeded`.
pub fn emit_budget_exceeded(
    analytics: &Arc<dyn AnalyticsEmitter>,
    distinct_raw: &str,
    props: BudgetExceededProps,
) {
    analytics.emit(AnalyticsEvent::budget_exceeded(
        hash_distinct_id(distinct_raw),
        props,
    ));
}

/// Emit `api_key_created`.
pub fn emit_api_key_created(
    analytics: &Arc<dyn AnalyticsEmitter>,
    distinct_raw: &str,
    props: ApiKeyCreatedProps,
) {
    analytics.emit(AnalyticsEvent::api_key_created(
        hash_distinct_id(distinct_raw),
        props,
    ));
}

/// Build request_completed props from response metadata headers / status.
#[must_use]
#[allow(clippy::too_many_arguments)] // mirrors PostHog property bag; keep flat for call sites
pub fn request_completed_props(
    model: impl Into<String>,
    provider: impl Into<String>,
    status: u16,
    stream: bool,
    failover: bool,
    latency_ms: u64,
    input_tokens: u64,
    output_tokens: u64,
    cost_micros: i64,
    route: Option<String>,
) -> RequestCompletedProps {
    RequestCompletedProps {
        model: model.into(),
        provider: provider.into(),
        status_class: status_class(status),
        stream,
        failover,
        latency_ms,
        input_tokens,
        output_tokens,
        cost_micros,
        route,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_analytics::{EventName, QueuedEmitter};
    use uuid::Uuid;

    fn sample_auth() -> AuthContext {
        AuthContext {
            installation_id: Uuid::from_u128(1),
            installation_external_id: "ext".into(),
            installation_name: "Test".into(),
            api_key_id: Uuid::from_u128(42),
            api_key_scope: "routing".into(),
        }
    }

    fn sample_request_props() -> RequestCompletedProps {
        request_completed_props(
            "gpt-4.1-mini",
            "openai",
            200,
            false,
            false,
            12,
            3,
            5,
            100,
            Some("/v1/chat/completions".into()),
        )
    }

    #[tokio::test]
    async fn emit_request_completed_records_hashed_event() {
        let q = Arc::new(QueuedEmitter::new());
        let emitter: Arc<dyn AnalyticsEmitter> = q.clone();
        emit_request_completed(&emitter, "rk_raw_secret", sample_request_props());
        let snap = q.snapshot().await;
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].name, EventName::RequestCompleted);
        assert_eq!(snap[0].distinct_id, hash_distinct_id("rk_raw_secret"));
        assert!(!snap[0].distinct_id.contains("rk_"));
        assert_eq!(snap[0].properties["status_class"], "2xx");
    }

    #[tokio::test]
    async fn emit_request_completed_for_auth_uses_api_key_id() {
        let q = Arc::new(QueuedEmitter::new());
        let emitter: Arc<dyn AnalyticsEmitter> = q.clone();
        let auth = sample_auth();
        emit_request_completed_for_auth(&emitter, &auth, sample_request_props());
        let snap = q.snapshot().await;
        assert_eq!(snap.len(), 1);
        assert_eq!(
            snap[0].distinct_id,
            hash_distinct_id(&auth.api_key_id.to_string())
        );
    }

    #[tokio::test]
    async fn emit_failover_triggered_records_event() {
        let q = Arc::new(QueuedEmitter::new());
        let emitter: Arc<dyn AnalyticsEmitter> = q.clone();
        emit_failover_triggered(
            &emitter,
            &sample_auth(),
            FailoverTriggeredProps {
                from_provider: "openai".into(),
                from_model: "gpt-4.1-mini".into(),
                to_provider: "anthropic".into(),
                to_model: "claude-haiku-4-5".into(),
                attempts: 2,
            },
        );
        let snap = q.snapshot().await;
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].name, EventName::FailoverTriggered);
        assert_eq!(snap[0].properties["attempts"], 2);
    }

    #[tokio::test]
    async fn emit_budget_exceeded_records_event() {
        let q = Arc::new(QueuedEmitter::new());
        let emitter: Arc<dyn AnalyticsEmitter> = q.clone();
        emit_budget_exceeded(
            &emitter,
            "tenant-1",
            BudgetExceededProps {
                budget_micros: 1_000,
                estimated_micros: Some(2_000),
                model: Some("gpt-4.1".into()),
            },
        );
        let snap = q.snapshot().await;
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].name, EventName::BudgetExceeded);
        assert_eq!(snap[0].properties["budget_micros"], 1_000);
    }

    #[tokio::test]
    async fn emit_api_key_created_records_event() {
        let q = Arc::new(QueuedEmitter::new());
        let emitter: Arc<dyn AnalyticsEmitter> = q.clone();
        emit_api_key_created(
            &emitter,
            "install-ext",
            ApiKeyCreatedProps {
                scope: "routing".into(),
                key_id: Some("key-1".into()),
            },
        );
        let snap = q.snapshot().await;
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].name, EventName::ApiKeyCreated);
        assert_eq!(snap[0].properties["scope"], "routing");
    }

    #[test]
    fn request_completed_props_maps_status_class() {
        let props = request_completed_props("m", "p", 503, true, true, 1, 0, 0, 0, None);
        assert_eq!(props.status_class, "5xx");
        assert!(props.stream);
        assert!(props.failover);
    }
}

//! Regression: escalated floor turns must persist / refresh self-hosted pins.
//! Mirrors upstream `TestRouteEscalatedPersistsSessionPinWhenFloorRoutingApplied`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Duration, TimeZone, Utc};
use router_core::{
    Decision, EscalationDecision, MemorySessionPinStore, Request, RouteCtx, RouteError,
    RoutingMetadata, SessionPinStore, StaticCatalog, Strategy,
};
use router_serving::{CostGatePolicy, TurnRequest, TurnRouter};
use uuid::Uuid;

struct FixedEscalationStrategy {
    calls: AtomicUsize,
    decision: Decision,
}

#[async_trait]
impl Strategy for FixedEscalationStrategy {
    async fn route(&self, _ctx: &RouteCtx, _req: Request) -> Result<Decision, RouteError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.decision.clone())
    }
}

fn escalated() -> Decision {
    Decision {
        provider: "anthropic".into(),
        model: "claude-opus-4-5".into(),
        effort: String::new(),
        reason: "hmm_policy".into(),
        metadata: Some(RoutingMetadata {
            strategy: Some("hmm".into()),
            policy_group: Some("high".into()),
            paired_model: None,
            paired_provider: None,
            candidate_models: vec![],
            classifier_predicted_label: None,
            classifier_probabilities: None,
            escalation: Some(EscalationDecision {
                baseline: "low".into(),
                effective: "high".into(),
                outcome: "floor".into(),
                constrained: true,
            }),
        }),
    }
}

#[tokio::test]
async fn route_escalated_persists_session_pin_when_floor_routing_applied() {
    let strategy = Arc::new(FixedEscalationStrategy {
        calls: AtomicUsize::new(0),
        decision: escalated(),
    });
    let pins = Arc::new(MemorySessionPinStore::new());
    let catalog = Arc::new(StaticCatalog);
    let router = TurnRouter::new(
        Arc::clone(&strategy) as Arc<FixedEscalationStrategy>,
        pins.clone() as Arc<dyn SessionPinStore>,
        catalog,
    );

    let key = [0xEEu8; 16];
    let installation = Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap();
    let role = "default_high";
    let now = Utc.with_ymd_and_hms(2026, 12, 14, 19, 0, 0).unwrap();

    let mut turn = TurnRequest::new(Request::default());
    turn.session_key = Some(key);
    turn.installation_id = installation;
    turn.pin_role = role.into();
    turn.now = now;
    turn.pin_ttl = Duration::hours(1);
    turn.cost = CostGatePolicy::default();
    // Need eligible candidates for force/cost paths; strategy ignores them.
    turn.request.candidates.models = vec!["claude-opus-4-5".into()];

    let got = router.route_escalated(turn.clone()).await.unwrap();
    assert_eq!(got.decision.model.as_str(), "claude-opus-4-5");
    assert_eq!(strategy.calls.load(Ordering::SeqCst), 1);

    let stored = pins
        .get(&key, role)
        .await
        .unwrap()
        .expect("escalated floor turn must persist an active session pin");
    assert_eq!(stored.model.as_str(), "claude-opus-4-5");
    assert_eq!(stored.provider.as_str(), "anthropic");
    assert_eq!(stored.turn_count, 1);

    // Subsequent escalated turn on the same model refreshes, extending
    // PinnedUntil while preserving last-turn token and served-model fields.
    let mut existing = stored;
    existing.last_input_tokens = 4200;
    existing.last_served_model = "gpt-5.6-sol".into();
    pins.upsert(existing.clone()).await.unwrap();

    let later = now + Duration::minutes(1);
    turn.now = later;
    let got = router.route_escalated(turn).await.unwrap();
    assert_eq!(got.decision.model.as_str(), "claude-opus-4-5");

    let refreshed = pins.get(&key, role).await.unwrap().expect("still active");
    assert_eq!(refreshed.model.as_str(), "claude-opus-4-5");
    assert!(refreshed.pinned_until > existing.pinned_until);
    assert_eq!(refreshed.last_input_tokens, 4200);
    assert_eq!(refreshed.last_served_model.as_str(), "gpt-5.6-sol");
}

#[tokio::test]
async fn route_escalated_skips_persist_when_session_pin_disabled() {
    let strategy = Arc::new(FixedEscalationStrategy {
        calls: AtomicUsize::new(0),
        decision: escalated(),
    });
    let pins = Arc::new(MemorySessionPinStore::new());
    let catalog = Arc::new(StaticCatalog);
    let router = TurnRouter::new(
        Arc::clone(&strategy) as Arc<FixedEscalationStrategy>,
        pins.clone() as Arc<dyn SessionPinStore>,
        catalog,
    );

    let key = [0x11u8; 16];
    let installation = Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap();
    let mut turn = TurnRequest::new(Request::default());
    turn.session_key = Some(key);
    turn.installation_id = installation;
    turn.session_pin_enabled = false;
    turn.pin_role = "default_high".into();
    turn.now = Utc.with_ymd_and_hms(2026, 12, 14, 19, 0, 0).unwrap();
    turn.pin_ttl = Duration::hours(1);
    turn.request.candidates.models = vec!["claude-opus-4-5".into()];

    let _ = router.route_escalated(turn).await.unwrap();
    assert!(
        pins.get(&key, "default_high").await.unwrap().is_none(),
        "disabled session pins must not persist even when floor routing applied"
    );
}

#[tokio::test]
async fn route_escalated_zero_ttl_falls_back_to_pin_session_ttl() {
    let strategy = Arc::new(FixedEscalationStrategy {
        calls: AtomicUsize::new(0),
        decision: escalated(),
    });
    let pins = Arc::new(MemorySessionPinStore::new());
    let catalog = Arc::new(StaticCatalog);
    let router = TurnRouter::new(
        Arc::clone(&strategy) as Arc<FixedEscalationStrategy>,
        pins.clone() as Arc<dyn SessionPinStore>,
        catalog,
    );

    let key = [0x22u8; 16];
    let installation = Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap();
    let now = Utc.with_ymd_and_hms(2026, 12, 14, 19, 0, 0).unwrap();
    let mut turn = TurnRequest::new(Request::default());
    turn.session_key = Some(key);
    turn.installation_id = installation;
    turn.pin_role = "default_high".into();
    turn.now = now;
    turn.pin_ttl = Duration::zero();
    turn.request.candidates.models = vec!["claude-opus-4-5".into()];

    let _ = router.route_escalated(turn).await.unwrap();
    let stored = pins
        .get(&key, "default_high")
        .await
        .unwrap()
        .expect("pin written");
    assert_eq!(
        stored.pinned_until,
        now + Duration::hours(1),
        "zero pin_ttl must fall back to PIN_SESSION_TTL (1h), not leave expiry at now"
    );
}

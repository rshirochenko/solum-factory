use super::*;
use crate::types::CostGatePolicy;
use async_trait::async_trait;
use chrono::Utc;
use router_core::{
    filter_candidates, Candidates, Capabilities, Catalog, Decision, FilterRequest,
    MemorySessionPinStore, Model, NewSessionPin, Pricing, ProviderBinding, Request, RouteCtx,
    RouteError, RoutingMetadata, SessionPin, Source, StaticCatalog, Strategy, Tier,
};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use uuid::Uuid;

struct StubStrategy {
    calls: AtomicUsize,
}

impl StubStrategy {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
        }
    }
}

#[async_trait]
impl Strategy for StubStrategy {
    async fn route(&self, ctx: &RouteCtx, req: Request) -> Result<Decision, RouteError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let id = req
            .candidates
            .models
            .first()
            .cloned()
            .ok_or(RouteError::NoEligibleProvider)?;
        let model = ctx
            .catalog
            .by_id(&id)
            .ok_or(RouteError::NoEligibleProvider)?;
        let binding = model
            .primary_binding()
            .ok_or(RouteError::NoEligibleProvider)?;
        Ok(Decision::new(
            binding.provider.clone(),
            model.id.clone(),
            "stub",
        ))
    }
}

fn router() -> (
    TurnRouter<StubStrategy>,
    Arc<StubStrategy>,
    Arc<MemorySessionPinStore>,
) {
    let strategy = Arc::new(StubStrategy::new());
    let pins = Arc::new(MemorySessionPinStore::new());
    let catalog: Arc<dyn Catalog> = Arc::new(StaticCatalog);
    let pin_store: Arc<dyn SessionPinStore> = pins.clone();
    (
        TurnRouter::new(Arc::clone(&strategy), pin_store, catalog),
        strategy,
        pins,
    )
}

fn base_turn(session_key: Option<[u8; 16]>) -> TurnRequest {
    let mut turn = TurnRequest::new(Request {
        candidates: filter_candidates(&StaticCatalog, &FilterRequest::default()),
        ..Request::default()
    });
    turn.session_key = session_key;
    turn.installation_id = Uuid::nil();
    turn.now = Utc::now();
    turn
}

async fn seed_pin(store: &MemorySessionPinStore, key: [u8; 16], model: &str, provider: &str) {
    store
        .upsert(SessionPin::new(NewSessionPin {
            session_key: key,
            installation_id: Uuid::nil(),
            provider: provider.into(),
            model: model.into(),
            reason: "seed".into(),
            strategy: "test".into(),
            now: Utc::now(),
            ttl: turn_ttl(),
        }))
        .await
        .unwrap();
}

fn turn_ttl() -> chrono::Duration {
    chrono::Duration::hours(1)
}

#[tokio::test]
async fn disabled_session_pin_skips_lookup_even_when_not_skip_flagged() {
    let (router, strategy, pins) = router();
    let key = [9u8; 16];
    seed_pin(&pins, key, "claude-haiku-4-5", "anthropic").await;

    let mut turn = base_turn(Some(key));
    turn.session_pin_enabled = false;
    turn.request.skip_session_pin = false;
    turn.cost = CostGatePolicy {
        cost_sensitivity: 0.9,
        ..CostGatePolicy::default()
    };

    let decision = router.route_turn(turn).await.unwrap();
    assert!(!decision.sticky_hit);
    assert_ne!(decision.source, TurnSource::SessionPin);
    assert_eq!(strategy.calls.load(Ordering::SeqCst), 0);
    assert!(pins
        .get(&key, SessionPin::DEFAULT_ROLE)
        .await
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn skip_session_pin_flag_skips_lookup_when_enabled() {
    let (router, strategy, pins) = router();
    let key = [10u8; 16];
    seed_pin(&pins, key, "claude-haiku-4-5", "anthropic").await;

    let mut turn = base_turn(Some(key));
    turn.session_pin_enabled = true;
    turn.request.skip_session_pin = true;
    turn.cost = CostGatePolicy {
        cost_sensitivity: 0.9,
        ..CostGatePolicy::default()
    };

    let decision = router.route_turn(turn).await.unwrap();
    assert!(!decision.sticky_hit);
    assert_ne!(decision.source, TurnSource::SessionPin);
    assert_eq!(strategy.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn disabled_pin_does_not_persist_after_strategy() {
    let (router, _, pins) = router();
    let key = [11u8; 16];
    let mut turn = base_turn(Some(key));
    turn.session_pin_enabled = false;
    turn.request.skip_session_pin = false;
    turn.cost = CostGatePolicy::default();

    let _ = router.route_turn(turn).await.unwrap();
    assert!(pins
        .get(&key, SessionPin::DEFAULT_ROLE)
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn pin_dropped_when_model_lacks_image_or_tool_capability() {
    async fn assert_pin_dropped(has_images: bool, has_tools: bool, key: [u8; 16]) {
        let model = Model {
            id: "no-caps".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 8_000,
            max_output_tokens: None,
            capabilities: Capabilities {
                supports_images: false,
                supports_tools: false,
                ..Capabilities::default()
            },
            providers: vec![ProviderBinding::primary("openai", Pricing::new(0.1, 0.2))],
        };
        let strategy = Arc::new(StubStrategy::new());
        let pins = Arc::new(MemorySessionPinStore::new());
        let catalog: Arc<dyn Catalog> = Arc::new(FixedCatalog(vec![model]));
        let router = TurnRouter::new(
            Arc::clone(&strategy),
            pins.clone() as Arc<dyn SessionPinStore>,
            catalog,
        );
        seed_pin(&pins, key, "no-caps", "openai").await;

        let mut turn = TurnRequest::new(Request {
            candidates: Candidates {
                models: vec!["no-caps".into()],
                ..Candidates::default()
            },
            has_images,
            has_tools,
            ..Request::default()
        });
        turn.session_key = Some(key);
        turn.now = Utc::now();

        let decision = router.route_turn(turn).await.unwrap();
        assert!(decision.pin_dropped);
        assert!(!decision.sticky_hit);
        assert_eq!(decision.source, TurnSource::Strategy);
        assert_eq!(strategy.calls.load(Ordering::SeqCst), 1);
    }

    assert_pin_dropped(true, false, [12u8; 16]).await;
    assert_pin_dropped(false, true, [13u8; 16]).await;
}

#[tokio::test]
async fn pin_remains_servable_when_request_does_not_need_missing_caps() {
    // Pin model lacks tools/images, but the turn does not require them —
    // sticky hit must succeed (kills has_* && !supports → ||).
    let model = Model {
        id: "no-caps".into(),
        source: Source::ClosedSource,
        tier: Tier::Low,
        context_window: 8_000,
        max_output_tokens: None,
        capabilities: Capabilities {
            supports_images: false,
            supports_tools: false,
            ..Capabilities::default()
        },
        providers: vec![ProviderBinding::primary("openai", Pricing::new(0.1, 0.2))],
    };
    let strategy = Arc::new(StubStrategy::new());
    let pins = Arc::new(MemorySessionPinStore::new());
    let catalog: Arc<dyn Catalog> = Arc::new(FixedCatalog(vec![model]));
    let router = TurnRouter::new(
        Arc::clone(&strategy),
        pins.clone() as Arc<dyn SessionPinStore>,
        catalog,
    );
    let key = [14u8; 16];
    seed_pin(&pins, key, "no-caps", "openai").await;

    let mut turn = TurnRequest::new(Request {
        candidates: Candidates {
            models: vec!["no-caps".into()],
            ..Candidates::default()
        },
        has_images: false,
        has_tools: false,
        ..Request::default()
    });
    turn.session_key = Some(key);
    turn.now = Utc::now();

    let decision = router.route_turn(turn).await.unwrap();
    assert!(decision.sticky_hit);
    assert!(!decision.pin_dropped);
    assert_eq!(decision.source, TurnSource::SessionPin);
    assert_eq!(decision.decision.model, "no-caps");
    assert_eq!(strategy.calls.load(Ordering::SeqCst), 0);
}

struct FixedCatalog(Vec<Model>);

impl Catalog for FixedCatalog {
    fn models(&self) -> &[Model] {
        &self.0
    }
}

async fn seed_pin_empty_policy_group(
    store: &MemorySessionPinStore,
    key: [u8; 16],
    model: &str,
    provider: &str,
) {
    let mut pin = SessionPin::new(NewSessionPin {
        session_key: key,
        installation_id: Uuid::nil(),
        provider: provider.into(),
        model: model.into(),
        reason: "seed".into(),
        strategy: "test".into(),
        now: Utc::now(),
        ttl: turn_ttl(),
    });
    pin.policy_group = String::new();
    store.upsert(pin).await.unwrap();
}

#[test]
fn empty_policy_group_string_falls_through_to_catalog_tier() {
    // Stay decisions can carry Some("") (defensive); deleting `!` in the
    // emptiness filter would keep the blank group and skip catalog lookup.
    let stay = Decision {
        provider: "anthropic".into(),
        model: "claude-sonnet-4-5".into(),
        effort: String::new(),
        reason: "session_pin".into(),
        metadata: Some(RoutingMetadata {
            strategy: Some("session_pin".into()),
            policy_group: Some(String::new()),
            paired_model: None,
            paired_provider: None,
            candidate_models: vec![],
            classifier_predicted_label: None,
            classifier_probabilities: None,
            escalation: None,
        }),
    };
    let group = resolve_shadow_pin_group(&stay, &StaticCatalog);
    assert_eq!(group.as_deref(), Some("medium"));
}

#[tokio::test]
async fn sticky_pin_empty_policy_group_metadata_is_none() {
    let (router, strategy, pins) = router();
    let key = [15u8; 16];
    seed_pin_empty_policy_group(&pins, key, "claude-sonnet-4-5", "anthropic").await;

    let mut turn = base_turn(Some(key));
    turn.cost = CostGatePolicy::default();

    let decision = router.route_turn(turn).await.unwrap();
    assert!(decision.sticky_hit);
    assert_eq!(strategy.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        decision
            .decision
            .metadata
            .as_ref()
            .and_then(|m| m.policy_group.as_ref()),
        None,
        "empty pin policy_group must not become Some(\"\")"
    );
}

struct ShadowFreshStrategy {
    calls: AtomicUsize,
    fresh: Decision,
}

impl ShadowFreshStrategy {
    fn new(fresh: Decision) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            fresh,
        }
    }
}

#[async_trait]
impl Strategy for ShadowFreshStrategy {
    async fn route(&self, _ctx: &RouteCtx, _req: Request) -> Result<Decision, RouteError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.fresh.clone())
    }
}

fn shadow_fresh_decision() -> Decision {
    let probs = BTreeMap::from([
        ("low".into(), 0.05),
        ("medium".into(), 0.25),
        ("high".into(), 0.45),
        ("maximum".into(), 0.25),
    ]);
    Decision {
        provider: "anthropic".into(),
        model: "claude-opus-4-5".into(),
        effort: String::new(),
        reason: "shadow-test".into(),
        metadata: Some(RoutingMetadata {
            strategy: Some("hmm".into()),
            policy_group: Some("high".into()),
            paired_model: None,
            paired_provider: None,
            candidate_models: vec![],
            classifier_predicted_label: Some("high".into()),
            classifier_probabilities: Some(probs),
            escalation: None,
        }),
    }
}

#[tokio::test]
async fn sticky_pin_cost_policy_emits_ordinal_tail_shadow() {
    let strategy = Arc::new(ShadowFreshStrategy::new(shadow_fresh_decision()));
    let pins = Arc::new(MemorySessionPinStore::new());
    let catalog: Arc<dyn Catalog> = Arc::new(StaticCatalog);
    let router = TurnRouter::new(
        Arc::clone(&strategy),
        pins.clone() as Arc<dyn SessionPinStore>,
        catalog,
    );
    let key = [16u8; 16];
    seed_pin_empty_policy_group(&pins, key, "claude-sonnet-4-5", "anthropic").await;

    let mut turn = base_turn(Some(key));
    turn.cost = CostGatePolicy {
        cost_sensitivity: 0.5,
        ..CostGatePolicy::default()
    };

    let decision = router.route_turn(turn).await.unwrap();
    assert!(decision.sticky_hit);
    assert_eq!(strategy.calls.load(Ordering::SeqCst), 1);
    let shadow = decision
        .ordinal_tail_shadow
        .expect("cost policy should compute counterfactual shadow");
    assert!(shadow.computed);
    assert_eq!(shadow.pin_policy_group, "medium");
    assert!((shadow.upper_tail_prob - 0.70).abs() < 1e-12);
}

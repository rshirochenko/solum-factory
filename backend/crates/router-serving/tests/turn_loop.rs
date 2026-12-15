//! Turn-loop precedence tests for `router-serving`.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use chrono::{Duration, Utc};
use router_core::{
    filter_candidates, Candidates, Catalog, Decision, FilterRequest, MemorySessionPinStore,
    NewSessionPin, Request, RouteCtx, RouteError, SessionPin, SessionPinStore, StaticCatalog,
    Strategy, Tier, DEFAULT_PIN_TTL,
};
use router_serving::{CostGatePolicy, ServingError, TurnRequest, TurnRouter, TurnSource};
use uuid::Uuid;

/// Strategy that records call counts and returns a fixed model when present,
/// otherwise the first eligible candidate (expensive-first when configured).
struct CountingStrategy {
    calls: AtomicUsize,
    /// Prefer highest estimated cost among eligible (proves cost gate capped the pool).
    prefer_expensive: bool,
    /// Optional fixed model id to return when still eligible.
    fixed_model: Option<String>,
}

impl CountingStrategy {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            prefer_expensive: false,
            fixed_model: None,
        }
    }

    fn prefer_expensive() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            prefer_expensive: true,
            fixed_model: None,
        }
    }

    fn fixed(model: &str) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            prefer_expensive: false,
            fixed_model: Some(model.into()),
        }
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl Strategy for CountingStrategy {
    async fn route(&self, ctx: &RouteCtx, req: Request) -> Result<Decision, RouteError> {
        self.calls.fetch_add(1, Ordering::SeqCst);

        if let Some(fixed) = &self.fixed_model {
            if req.candidates.models.iter().any(|m| m == fixed)
                && req.candidates.hard_filter_violation(fixed).is_none()
            {
                let model = ctx
                    .catalog
                    .by_id(fixed)
                    .ok_or(RouteError::NoEligibleProvider)?;
                let binding = model
                    .binding_preferring(req.preferred_provider.as_deref())
                    .ok_or(RouteError::NoEligibleProvider)?;
                return Ok(Decision::new(
                    binding.provider.clone(),
                    model.id.clone(),
                    "stub_fixed",
                ));
            }
        }

        let preferred = req
            .preferred_provider
            .as_deref()
            .or(req.candidates.preferred_provider.as_deref());

        let mut best: Option<(String, String, i64)> = None;
        for id in &req.candidates.models {
            if req.candidates.hard_filter_violation(id).is_some() {
                continue;
            }
            if req.candidates.automatically_excludes(id) {
                continue;
            }
            let Some(model) = ctx.catalog.by_id(id) else {
                continue;
            };
            let Some(binding) = model.binding_preferring(preferred) else {
                continue;
            };
            let cost =
                binding.price.input_cost_micros(1_000) + binding.price.output_cost_micros(500);
            let replace = match &best {
                None => true,
                Some((_, _, cur)) => {
                    if self.prefer_expensive {
                        cost > *cur
                    } else {
                        cost < *cur
                    }
                }
            };
            if replace {
                best = Some((binding.provider.to_string(), model.id.clone(), cost));
            }
        }

        let (provider, model, _) = best.ok_or(RouteError::NoEligibleProvider)?;
        Ok(Decision::new(provider, model, "stub_strategy"))
    }
}

fn all_candidates() -> Candidates {
    filter_candidates(&StaticCatalog, &FilterRequest::default())
}

fn router_with(
    strategy: CountingStrategy,
) -> (
    TurnRouter<CountingStrategy>,
    Arc<CountingStrategy>,
    Arc<MemorySessionPinStore>,
) {
    let strategy = Arc::new(strategy);
    let pins = Arc::new(MemorySessionPinStore::new());
    let catalog: Arc<dyn Catalog> = Arc::new(StaticCatalog);
    let pin_store: Arc<dyn SessionPinStore> = pins.clone();
    let router = TurnRouter::new(Arc::clone(&strategy), pin_store, catalog);
    (router, strategy, pins)
}

fn base_turn(session_key: Option<[u8; 16]>) -> TurnRequest {
    let mut turn = TurnRequest::new(Request {
        candidates: all_candidates(),
        ..Request::default()
    });
    turn.session_key = session_key;
    turn.installation_id = Uuid::nil();
    turn.session_pin_enabled = true;
    turn.now = Utc::now();
    turn.pin_ttl = DEFAULT_PIN_TTL;
    turn
}

async fn seed_pin(
    store: &MemorySessionPinStore,
    session_key: [u8; 16],
    model: &str,
    provider: &str,
) {
    let pin = SessionPin::new(NewSessionPin {
        session_key,
        installation_id: Uuid::nil(),
        provider: provider.into(),
        model: model.into(),
        reason: "seed".into(),
        strategy: "hmm".into(),
        now: Utc::now(),
        ttl: DEFAULT_PIN_TTL,
    });
    store.upsert(pin).await.unwrap();
}

#[tokio::test]
async fn force_model_overrides_pin_and_strategy() {
    let (router, strategy, pins) = router_with(CountingStrategy::fixed("claude-opus-4-6"));
    let key = [1u8; 16];
    seed_pin(&pins, key, "claude-haiku-4-5", "anthropic").await;

    let mut turn = base_turn(Some(key));
    turn.request.force_model = Some("claude-sonnet-4-5".into());

    let decision = router.route_turn(turn).await.unwrap();
    assert_eq!(decision.source, TurnSource::ForceModel);
    assert!(decision.force_honoured);
    assert_eq!(decision.model(), "claude-sonnet-4-5");
    assert_eq!(strategy.call_count(), 0);
    assert!(!decision.sticky_hit);
}

#[tokio::test]
async fn force_model_errors_when_excluded() {
    let (router, strategy, _) = router_with(CountingStrategy::new());
    let mut candidates = all_candidates();
    candidates
        .excluded_models
        .insert("claude-sonnet-4-5".into());
    candidates.models.retain(|m| m != "claude-sonnet-4-5");

    let mut turn = base_turn(None);
    turn.request.candidates = candidates;
    turn.request.force_model = Some("claude-sonnet-4-5".into());

    let err = router.route_turn(turn).await.unwrap_err();
    assert!(matches!(err, ServingError::ForceModelExcluded { .. }));
    assert_eq!(strategy.call_count(), 0);
}

#[tokio::test]
async fn force_model_errors_when_unknown() {
    let (router, strategy, _) = router_with(CountingStrategy::new());
    let mut turn = base_turn(None);
    turn.request.force_model = Some("not-a-real-model".into());
    let err = router.route_turn(turn).await.unwrap_err();
    assert!(matches!(err, ServingError::ForceModelUnknown { .. }));
    assert_eq!(strategy.call_count(), 0);
}

#[tokio::test]
async fn sticky_pin_hit_skips_strategy() {
    let (router, strategy, pins) = router_with(CountingStrategy::prefer_expensive());
    let key = [2u8; 16];
    seed_pin(&pins, key, "claude-haiku-4-5", "anthropic").await;

    let turn = base_turn(Some(key));
    let decision = router.route_turn(turn).await.unwrap();

    assert_eq!(decision.source, TurnSource::SessionPin);
    assert!(decision.sticky_hit);
    assert_eq!(decision.model(), "claude-haiku-4-5");
    assert_eq!(strategy.call_count(), 0, "sticky hit must not re-score");

    // Pin refreshed in store.
    let loaded = pins
        .get(&key, SessionPin::DEFAULT_ROLE)
        .await
        .unwrap()
        .expect("pin present");
    assert!(loaded.turn_count >= 2);
}

#[tokio::test]
async fn sticky_pin_dropped_when_excluded_then_reroutes() {
    let (router, strategy, pins) = router_with(CountingStrategy::fixed("gpt-4.1-mini"));
    let key = [3u8; 16];
    seed_pin(&pins, key, "claude-haiku-4-5", "anthropic").await;

    let mut candidates = all_candidates();
    candidates.excluded_models.insert("claude-haiku-4-5".into());
    candidates.models.retain(|m| m != "claude-haiku-4-5");

    let mut turn = base_turn(Some(key));
    turn.request.candidates = candidates;

    let decision = router.route_turn(turn).await.unwrap();
    assert!(decision.pin_dropped);
    assert!(!decision.sticky_hit);
    assert_ne!(decision.model(), "claude-haiku-4-5");
    assert_eq!(strategy.call_count(), 1);
    let stored = pins
        .get(&key, SessionPin::DEFAULT_ROLE)
        .await
        .unwrap()
        .expect("replacement pin persisted");
    assert_ne!(stored.model, "claude-haiku-4-5");
}

#[tokio::test]
async fn sticky_pin_dropped_when_automatically_excluded() {
    let (router, strategy, pins) = router_with(CountingStrategy::fixed("claude-sonnet-4-5"));
    let key = [4u8; 16];
    seed_pin(&pins, key, "gpt-4.1-mini", "openai").await;

    let mut candidates = all_candidates();
    candidates
        .automatic_excluded_models
        .insert("gpt-4.1-mini".into());

    let mut turn = base_turn(Some(key));
    turn.request.candidates = candidates;

    let decision = router.route_turn(turn).await.unwrap();
    assert!(decision.pin_dropped);
    assert_eq!(strategy.call_count(), 1);
    assert_ne!(decision.model(), "gpt-4.1-mini");
}

#[tokio::test]
async fn cost_gate_downgrades_to_cheaper_arm() {
    // Expensive-preferring strategy would pick opus; high cost sensitivity resolves
    // via cost gate without calling strategy.
    let (router, strategy, _) = router_with(CountingStrategy::prefer_expensive());
    let mut turn = base_turn(None);
    turn.session_pin_enabled = false;
    turn.cost = CostGatePolicy {
        cost_sensitivity: 0.9,
        escalation_floor: Tier::Unknown,
        ..CostGatePolicy::default()
    };

    let decision = router.route_turn(turn).await.unwrap();
    assert!(decision.cost_gate_applied);
    assert_eq!(decision.source, TurnSource::CostGate);
    assert_eq!(strategy.call_count(), 0);
    let model = StaticCatalog.by_id(decision.model()).unwrap();
    assert_eq!(model.tier, Tier::Low);
}

#[tokio::test]
async fn cost_gate_respects_escalation_floor() {
    let (router, strategy, _) = router_with(CountingStrategy::prefer_expensive());
    let mut turn = base_turn(None);
    turn.session_pin_enabled = false;
    turn.cost = CostGatePolicy {
        cost_sensitivity: 0.95,
        escalation_floor: Tier::High,
        ..CostGatePolicy::default()
    };

    let decision = router.route_turn(turn).await.unwrap();
    assert_eq!(decision.source, TurnSource::CostGate);
    assert_eq!(strategy.call_count(), 0);
    let model = StaticCatalog.by_id(decision.model()).unwrap();
    assert_eq!(model.tier, Tier::High);
    assert!(decision.cost_gate_applied);
}

#[tokio::test]
async fn cost_gate_budget_caps_expensive_models() {
    let (router, strategy, _) = router_with(CountingStrategy::prefer_expensive());
    let mut turn = base_turn(None);
    turn.session_pin_enabled = false;
    // Tiny budget: only nano-class arms (~0.10/0.40 per 1M) survive.
    turn.cost = CostGatePolicy {
        cost_sensitivity: 0.0,
        budget_micros: Some(router_core::UsdMicros::from_raw(500)), // 0.0005 USD for 1k in + 500 out
        estimated_input_tokens: 1_000,
        estimated_output_tokens: 500,
        escalation_floor: Tier::Unknown,
    };

    let decision = router.route_turn(turn).await.unwrap();
    assert_eq!(decision.source, TurnSource::CostGate);
    assert_eq!(strategy.call_count(), 0);
    // Budget must exclude expensive mid/high arms; cheapest survivors include
    // gpt nano/mini and open-roster flash models (upstream eb256eef).
    let model = decision.model();
    assert!(
        model.contains("nano")
            || model.contains("mini")
            || model.contains("flash")
            || model.contains("haiku"),
        "expected budget-cheap model, got {model}"
    );
    let tier = StaticCatalog.by_id(model).unwrap().tier;
    assert!(
        matches!(tier, Tier::Low | Tier::Unknown),
        "budget survivor should stay low-tier, got {tier:?} for {model}"
    );
}

#[tokio::test]
async fn strategy_fallback_persists_sticky_pin() {
    let (router, strategy, pins) = router_with(CountingStrategy::fixed("claude-sonnet-4-5"));
    let key = [5u8; 16];
    let mut turn = base_turn(Some(key));
    // Mild floor only — does not fully resolve; strategy runs.
    turn.cost = CostGatePolicy {
        cost_sensitivity: 0.1,
        escalation_floor: Tier::Low,
        ..CostGatePolicy::default()
    };

    let decision = router.route_turn(turn).await.unwrap();
    assert_eq!(decision.source, TurnSource::Strategy);
    assert_eq!(strategy.call_count(), 1);
    assert_eq!(decision.model(), "claude-sonnet-4-5");

    let pin = pins
        .get(&key, SessionPin::DEFAULT_ROLE)
        .await
        .unwrap()
        .expect("pin written");
    assert_eq!(pin.model, "claude-sonnet-4-5");
}

#[tokio::test]
async fn sticky_pin_reuse_latency_under_50ms() {
    let (router, strategy, pins) = router_with(CountingStrategy::prefer_expensive());
    let key = [6u8; 16];
    seed_pin(&pins, key, "gpt-4.1-mini", "openai").await;

    // Warm path once (lock / hashmap init).
    let _ = router.route_turn(base_turn(Some(key))).await.unwrap();
    assert_eq!(strategy.call_count(), 0);

    let started = Instant::now();
    let decision = router.route_turn(base_turn(Some(key))).await.unwrap();
    let elapsed_ms = started.elapsed().as_millis();

    assert!(decision.sticky_hit);
    assert!(
        elapsed_ms < 50,
        "sticky reuse took {elapsed_ms}ms (budget 50ms)"
    );
    assert!(
        decision.route_latency_ms < 50,
        "recorded route_latency_ms={}",
        decision.route_latency_ms
    );
}

#[tokio::test]
async fn force_outranks_cost_gate() {
    let (router, strategy, _) = router_with(CountingStrategy::new());
    let mut turn = base_turn(None);
    turn.request.force_model = Some("claude-opus-4-6".into());
    turn.cost = CostGatePolicy {
        cost_sensitivity: 1.0,
        ..CostGatePolicy::default()
    };
    let decision = router.route_turn(turn).await.unwrap();
    assert_eq!(decision.model(), "claude-opus-4-6");
    assert_eq!(decision.source, TurnSource::ForceModel);
    assert_eq!(strategy.call_count(), 0);
}

#[tokio::test]
async fn expired_pin_is_not_reused_but_left_in_store() {
    let (router, strategy, pins) = router_with(CountingStrategy::fixed("gpt-5-mini"));
    let key = [7u8; 16];
    let mut pin = SessionPin::new(NewSessionPin {
        session_key: key,
        installation_id: Uuid::nil(),
        provider: "anthropic".into(),
        model: "claude-haiku-4-5".into(),
        reason: "seed".into(),
        strategy: "hmm".into(),
        now: Utc::now() - Duration::hours(2),
        ttl: Duration::minutes(5),
    });
    pin.pinned_until = Utc::now() - Duration::minutes(1);
    pins.upsert(pin).await.unwrap();

    let mut turn = base_turn(Some(key));
    turn.cost = CostGatePolicy::default();

    let decision = router.route_turn(turn).await.unwrap();
    assert!(!decision.sticky_hit);
    assert!(!decision.pin_dropped, "expiry leaves pin in storage");
    assert_eq!(strategy.call_count(), 1);
    assert!(pins
        .get(&key, SessionPin::DEFAULT_ROLE)
        .await
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn enabled_providers_drop_ineligible_pin() {
    let (router, strategy, pins) = router_with(CountingStrategy::fixed("gpt-4.1-mini"));
    let key = [8u8; 16];
    seed_pin(&pins, key, "claude-haiku-4-5", "anthropic").await;

    let mut turn = base_turn(Some(key));
    turn.enabled_providers = Some(HashSet::from(["openai".to_string()]));
    // Pin provider anthropic not enabled → drop + re-route.
    let decision = router.route_turn(turn).await.unwrap();
    assert!(decision.pin_dropped);
    assert_eq!(strategy.call_count(), 1);
    assert_eq!(decision.model(), "gpt-4.1-mini");
}

/// Regression for TLA finding #41: concurrent sticky hits must not lose turn_count
/// increments under the old get→touch→LWW upsert race.
#[tokio::test]
async fn concurrent_sticky_hits_preserve_turn_count() {
    let (router, strategy, pins) = router_with(CountingStrategy::prefer_expensive());
    let key = [9u8; 16];
    seed_pin(&pins, key, "claude-haiku-4-5", "anthropic").await;

    let router = Arc::new(router);
    const WORKERS: i32 = 8;
    let mut handles = Vec::with_capacity(WORKERS as usize);
    for _ in 0..WORKERS {
        let router = Arc::clone(&router);
        handles.push(tokio::spawn(async move {
            let decision = router.route_turn(base_turn(Some(key))).await.unwrap();
            assert!(decision.sticky_hit);
            assert_eq!(decision.model(), "claude-haiku-4-5");
        }));
    }
    for handle in handles {
        handle.await.unwrap();
    }

    assert_eq!(strategy.call_count(), 0);
    let loaded = pins
        .get(&key, SessionPin::DEFAULT_ROLE)
        .await
        .unwrap()
        .expect("pin present");
    assert_eq!(
        loaded.turn_count,
        1 + WORKERS,
        "CAS sticky refresh must retain every concurrent turn_count increment"
    );
}

/// Stale in-flight refresh must not resurrect a pin deleted for ineligibility.
#[tokio::test]
async fn sticky_cas_does_not_resurrect_deleted_pin() {
    let pins = Arc::new(MemorySessionPinStore::new());
    let key = [10u8; 16];
    seed_pin(&pins, key, "claude-haiku-4-5", "anthropic").await;

    let mut pin = pins
        .get(&key, SessionPin::DEFAULT_ROLE)
        .await
        .unwrap()
        .expect("seeded");
    let seen = pin.turn_count;
    pin.touch(Utc::now(), DEFAULT_PIN_TTL);

    pins.delete(&key, SessionPin::DEFAULT_ROLE).await.unwrap();
    assert!(
        !pins.compare_and_swap(pin, seen).await.unwrap(),
        "CAS after delete must fail"
    );
    assert!(
        pins.get(&key, SessionPin::DEFAULT_ROLE)
            .await
            .unwrap()
            .is_none(),
        "deleted pin must stay gone"
    );
}

/// Stale CAS after delete→strategy recreate must not rewrite the new incarnation.
#[tokio::test]
async fn sticky_cas_does_not_overwrite_recreated_pin() {
    let (router, strategy, pins) = router_with(CountingStrategy::fixed("gpt-4.1-mini"));
    let key = [11u8; 16];
    seed_pin(&pins, key, "claude-haiku-4-5", "anthropic").await;

    let mut stale = pins
        .get(&key, SessionPin::DEFAULT_ROLE)
        .await
        .unwrap()
        .expect("seeded");
    let seen = stale.turn_count;
    stale.touch(Utc::now(), DEFAULT_PIN_TTL);

    // Drop ineligible pin and let strategy persist a replacement.
    let mut candidates = all_candidates();
    candidates.excluded_models.insert("claude-haiku-4-5".into());
    candidates.models.retain(|m| m != "claude-haiku-4-5");
    let mut turn = base_turn(Some(key));
    turn.request.candidates = candidates;
    let decision = router.route_turn(turn).await.unwrap();
    assert!(decision.pin_dropped);
    assert_eq!(strategy.call_count(), 1);

    let replacement = pins
        .get(&key, SessionPin::DEFAULT_ROLE)
        .await
        .unwrap()
        .expect("strategy pin");
    assert_eq!(replacement.model, "gpt-4.1-mini");

    assert!(
        !pins.compare_and_swap(stale, seen).await.unwrap(),
        "stale incarnation CAS must fail against recreated pin"
    );
    let after = pins
        .get(&key, SessionPin::DEFAULT_ROLE)
        .await
        .unwrap()
        .expect("still present");
    assert_eq!(after.model, "gpt-4.1-mini");
    assert_eq!(after.first_pinned_at, replacement.first_pinned_at);
}

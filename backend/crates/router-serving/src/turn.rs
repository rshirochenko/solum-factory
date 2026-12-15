//! Serving turn-loop orchestrator (force → pin → cost gate → strategy).

use std::sync::Arc;
use std::time::Instant;

use router_core::{
    Catalog, Decision, NewSessionPin, RouteCtx, RoutingMetadata, SessionPin, SessionPinMachine,
    SessionPinStep, SessionPinStore, Strategy,
};
use tracing::{debug, info_span, Instrument};

use crate::cost_gate::apply_cost_gate;
use crate::error::ServingError;
use crate::force::resolve_force_model;
use crate::ordinal_tail_shadow::{
    compute_ordinal_tail_shadow, tier_to_ordinal_group, OrdinalTailShadow,
};
use crate::types::{TurnDecision, TurnRequest, TurnSource};

/// Turn-loop router: applies serving precedence, then optionally scores via [`Strategy`].
pub struct TurnRouter<S: Strategy> {
    strategy: Arc<S>,
    pin_store: Arc<dyn SessionPinStore>,
    catalog: Arc<dyn Catalog>,
}

impl<S: Strategy> TurnRouter<S> {
    pub fn new(
        strategy: Arc<S>,
        pin_store: Arc<dyn SessionPinStore>,
        catalog: Arc<dyn Catalog>,
    ) -> Self {
        Self {
            strategy,
            pin_store,
            catalog,
        }
    }

    pub fn catalog(&self) -> &Arc<dyn Catalog> {
        &self.catalog
    }

    pub fn pin_store(&self) -> &Arc<dyn SessionPinStore> {
        &self.pin_store
    }

    /// Resolve one turn under strict precedence:
    /// 1. `force_model`
    /// 2. sticky session pin
    /// 3. basic cost gate (may fully resolve under high sensitivity / budget)
    /// 4. [`Strategy::route`] + optional sticky pin persist
    pub async fn route_turn(&self, turn: TurnRequest) -> Result<TurnDecision, ServingError> {
        let started = Instant::now();
        let mut pin_dropped = false;

        {
            let _span = info_span!(
                "route.candidates",
                candidate_count = turn.request.candidates.models.len(),
                has_force = turn.force_model().is_some(),
            )
            .entered();
            debug!(
                models = turn.request.candidates.models.len(),
                "turn candidates ready"
            );
        }

        // 1. force_model
        if let Some(decision) = resolve_force_model(self.catalog.as_ref(), &turn)? {
            return Ok(finish(
                decision,
                TurnSource::ForceModel,
                started,
                TurnFlags {
                    sticky_hit: false,
                    pin_dropped: false,
                    force_honoured: true,
                    cost_gate_applied: false,
                },
                None,
            ));
        }

        // 2. sticky pin lookup
        let pin_lookup = async { self.lookup_sticky_pin(&turn, &mut pin_dropped).await }
            .instrument(info_span!("route.pin_lookup"));
        if let Some(decision) = pin_lookup.await? {
            // Cost-gate path analogue: optional counterfactual shadow (never changes serve).
            // Sticky reuse stays strategy-free unless cost policy asks for offline eval.
            let shadow = if turn.cost.applies() {
                self.shadow_ordinal_tail(&turn, &decision).await
            } else {
                None
            };
            return Ok(finish(
                decision,
                TurnSource::SessionPin,
                started,
                TurnFlags {
                    sticky_hit: true,
                    pin_dropped,
                    force_honoured: false,
                    cost_gate_applied: false,
                },
                shadow,
            ));
        }

        // 3. basic cost gate (continuity)
        let continuity = async {
            let outcome = apply_cost_gate(self.catalog.as_ref(), &turn, turn.candidates());
            if outcome.candidates.models.is_empty() && outcome.applied {
                return Err(ServingError::NoEligibleCandidates);
            }
            Ok(outcome)
        }
        .instrument(info_span!("route.continuity"));
        let gate = continuity.await?;

        if let Some(decision) = gate.resolved.clone() {
            self.maybe_persist_pin(&turn, &decision).await?;
            return Ok(finish(
                decision,
                TurnSource::CostGate,
                started,
                TurnFlags {
                    sticky_hit: false,
                    pin_dropped,
                    force_honoured: false,
                    cost_gate_applied: gate.applied,
                },
                None,
            ));
        }

        // 4. strategy select
        let mut req = turn.request.clone();
        req.candidates = gate.candidates;
        req.force_model = None;
        req.skip_session_pin = true; // serving owns pin lifecycle

        let ctx = RouteCtx::new(Arc::clone(&self.catalog));
        let decision = async {
            self.strategy
                .route(&ctx, req)
                .await
                .map_err(ServingError::from)
        }
        .instrument(info_span!("route.select"))
        .await?;

        self.maybe_persist_pin(&turn, &decision).await?;

        let self_shadow = {
            let group = decision
                .metadata
                .as_ref()
                .and_then(|m| m.policy_group.as_deref())
                .unwrap_or("");
            let shadow = compute_ordinal_tail_shadow(&decision.model, group, &decision);
            shadow.computed.then_some(shadow)
        };

        Ok(finish(
            decision,
            TurnSource::Strategy,
            started,
            TurnFlags {
                sticky_hit: false,
                pin_dropped,
                force_honoured: false,
                cost_gate_applied: gate.applied,
            },
            self_shadow,
        ))
    }

    /// Counterfactual fresh strategy decision used only for ordinal-tail shadow.
    async fn shadow_ordinal_tail(
        &self,
        turn: &TurnRequest,
        stay: &Decision,
    ) -> Option<OrdinalTailShadow> {
        let pin_group = resolve_shadow_pin_group(stay, self.catalog.as_ref())?;

        let mut req = turn.request.clone();
        req.force_model = None;
        req.skip_session_pin = true;
        req.session_pin = None;
        let ctx = RouteCtx::new(Arc::clone(&self.catalog));
        let fresh = self.strategy.route(&ctx, req).await.ok()?;
        let shadow = compute_ordinal_tail_shadow(&stay.model, &pin_group, &fresh);
        shadow.computed.then_some(shadow)
    }

    async fn lookup_sticky_pin(
        &self,
        turn: &TurnRequest,
        pin_dropped: &mut bool,
    ) -> Result<Option<Decision>, ServingError> {
        if !turn.session_pin_enabled || turn.request.skip_session_pin {
            return Ok(None);
        }
        let Some(session_key) = turn.session_key.as_ref() else {
            return Ok(None);
        };

        // Compare-and-swap refresh (TLA SessionPin UseCompareAndSwap): on a lost race,
        // retry get→decide→CAS so turn_count increments are not lost to LWW upsert.
        // Do not fall through to strategy on contention — that would blind-upsert and
        // clobber concurrent sticky CAS winners.
        loop {
            let mut machine = SessionPinMachine::new();
            let loaded = self.pin_store.get(session_key, &turn.pin_role).await?;
            let _ = machine.step(SessionPinStep::Load);
            tla_pin_event(
                "Load",
                loaded.as_ref().map(|p| p.turn_count as i64).unwrap_or(-1),
                loaded.is_some(),
            );
            let Some(mut pin) = loaded else {
                return Ok(None);
            };

            if !pin.is_fresh(turn.now) {
                debug!(model = %pin.model, "session pin expired; treating as missing");
                let _ = machine.step(SessionPinStep::Decide);
                tla_pin_event("Decide", pin.turn_count as i64, true);
                return Ok(None);
            }

            // Prod-path invariant: pin provider/model consistency (never panic).
            let _ = crate::invariants::check_pin_consistency(&pin);

            if !self.pin_still_servable(turn, &pin) {
                debug!(
                    model = %pin.model,
                    provider = %pin.provider,
                    "session pin ineligible; invalidating"
                );
                let _ = machine.step(SessionPinStep::MarkIneligible);
                tla_pin_event("MarkIneligible", pin.turn_count as i64, true);
                tla_pin_event("Decide", pin.turn_count as i64, true);
                self.pin_store.delete(session_key, &turn.pin_role).await?;
                let _ = machine.step(SessionPinStep::DeletePin);
                tla_pin_event("DeletePin", 0, false);
                *pin_dropped = true;
                return Ok(None);
            }

            let seen = pin.turn_count;
            pin.touch(turn.now, turn.pin_ttl);
            let _ = machine.step(SessionPinStep::Decide);
            tla_pin_event("Decide", pin.turn_count as i64, true);
            if self.pin_store.compare_and_swap(pin.clone(), seen).await? {
                let _ = machine.step(SessionPinStep::Upsert);
                tla_pin_event("Upsert", pin.turn_count as i64, true);
                return Ok(Some(Decision {
                    provider: pin.provider.clone(),
                    model: pin.model.clone(),
                    effort: pin.effort.clone(),
                    reason: "session_pin".into(),
                    metadata: Some(RoutingMetadata {
                        strategy: Some(if pin.strategy.is_empty() {
                            "session_pin".into()
                        } else {
                            pin.strategy.clone()
                        }),
                        policy_group: (!pin.policy_group.is_empty())
                            .then(|| pin.policy_group.clone()),
                        paired_model: None,
                        paired_provider: None,
                        candidate_models: turn.request.candidates.models.clone(),
                        classifier_predicted_label: None,
                        classifier_probabilities: None,
                        escalation: None,
                    }),
                }));
            }
            // CAS lost: emit Upsert for the Spec's failed-CAS step (pc→idle,
            // store unchanged), then retry from Load.
            machine.cas_lost_retry();
            let after = self.pin_store.get(session_key, &turn.pin_role).await?;
            tla_pin_event(
                "Upsert",
                after.as_ref().map(|p| p.turn_count as i64).unwrap_or(0),
                after.is_some(),
            );
        }
    }

    fn pin_still_servable(&self, turn: &TurnRequest, pin: &SessionPin) -> bool {
        if !turn
            .request
            .candidates
            .automatic_pin_eligible(pin, turn.enabled_providers.as_ref())
        {
            return false;
        }
        let Some(model) = self.catalog.by_id(&pin.model) else {
            return false;
        };
        if turn.request.has_images && !model.capabilities.supports_images {
            return false;
        }
        if turn.request.has_tools && !model.capabilities.supports_tools {
            return false;
        }
        true
    }

    async fn maybe_persist_pin(
        &self,
        turn: &TurnRequest,
        decision: &Decision,
    ) -> Result<(), ServingError> {
        if !turn.session_pin_enabled || turn.request.skip_session_pin {
            return Ok(());
        }
        let Some(session_key) = turn.session_key else {
            return Ok(());
        };

        let strategy = decision
            .metadata
            .as_ref()
            .and_then(|m| m.strategy.clone())
            .unwrap_or_else(|| "strategy".into());
        let policy_group = decision
            .metadata
            .as_ref()
            .and_then(|m| m.policy_group.clone())
            .unwrap_or_default();

        let mut pin = SessionPin::new(NewSessionPin {
            session_key,
            installation_id: turn.installation_id,
            provider: decision.provider.clone(),
            model: decision.model.clone(),
            reason: decision.reason.clone(),
            strategy,
            now: turn.now,
            ttl: turn.pin_ttl,
        });
        pin.role = turn.pin_role.clone();
        pin.effort = decision.effort.clone();
        pin.policy_group = policy_group;
        // Never LWW-clobber a fresh sticky pin held by concurrent CAS refreshers.
        let _ = self
            .pin_store
            .upsert_absent_or_expired(pin, turn.now)
            .await?;
        Ok(())
    }
}

struct TurnFlags {
    sticky_hit: bool,
    pin_dropped: bool,
    force_honoured: bool,
    cost_gate_applied: bool,
}

#[inline(always)]
fn tla_pin_event(event: &str, turn_count: i64, pin_present: bool) {
    #[cfg(feature = "tla-trace")]
    {
        use serde_json::json;
        router_tla_trace::emit(
            event,
            "session_pin",
            router_tla_trace::fields_from(&[
                ("turnCount", json!(turn_count)),
                ("pinPresent", json!(pin_present)),
                ("worker", json!(router_tla_trace::worker())),
            ]),
        );
    }
    #[cfg(not(feature = "tla-trace"))]
    {
        let _ = (event, turn_count, pin_present);
    }
}

/// Resolve the ordinal pin group for a stay decision: prefer a non-empty
/// `policy_group`, else catalog tier. Empty `Some("")` must fall through so
/// `delete !` in the emptiness filter cannot pin an invalid blank group.
fn resolve_shadow_pin_group(stay: &Decision, catalog: &dyn Catalog) -> Option<String> {
    stay.metadata
        .as_ref()
        .and_then(|m| m.policy_group.as_deref())
        .filter(|g| !g.is_empty())
        .map(str::to_string)
        .or_else(|| {
            catalog
                .by_id(&stay.model)
                .and_then(|m| tier_to_ordinal_group(m.tier).map(str::to_string))
        })
}

fn finish(
    decision: Decision,
    source: TurnSource,
    started: Instant,
    flags: TurnFlags,
    ordinal_tail_shadow: Option<OrdinalTailShadow>,
) -> TurnDecision {
    let route_latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    debug!(
        model = %decision.model,
        provider = %decision.provider,
        ?source,
        route_latency_ms,
        sticky_hit = flags.sticky_hit,
        "turn decision"
    );
    TurnDecision {
        decision,
        source,
        sticky_hit: flags.sticky_hit,
        pin_dropped: flags.pin_dropped,
        force_honoured: flags.force_honoured,
        cost_gate_applied: flags.cost_gate_applied,
        route_latency_ms,
        ordinal_tail_shadow,
    }
}

#[cfg(test)]
mod tests {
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
}

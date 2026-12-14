//! Serving turn-loop orchestrator (force → pin → cost gate → strategy).

use std::sync::Arc;
use std::time::Instant;

use router_core::{
    Catalog, Decision, NewSessionPin, RouteCtx, RoutingMetadata, SessionPin, SessionPinStore,
    Strategy,
};
use tracing::{debug, info_span, Instrument};

use crate::cost_gate::apply_cost_gate;
use crate::error::ServingError;
use crate::force::resolve_force_model;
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
            ));
        }

        // 2. sticky pin lookup
        let pin_lookup = async { self.lookup_sticky_pin(&turn, &mut pin_dropped).await }
            .instrument(info_span!("route.pin_lookup"));
        if let Some(decision) = pin_lookup.await? {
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
        ))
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
            let loaded = self.pin_store.get(session_key, &turn.pin_role).await?;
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
                tla_pin_event("Decide", pin.turn_count as i64, true);
                return Ok(None);
            }

            if !self.pin_still_servable(turn, &pin) {
                debug!(
                    model = %pin.model,
                    provider = %pin.provider,
                    "session pin ineligible; invalidating"
                );
                tla_pin_event("MarkIneligible", pin.turn_count as i64, true);
                tla_pin_event("Decide", pin.turn_count as i64, true);
                self.pin_store.delete(session_key, &turn.pin_role).await?;
                tla_pin_event("DeletePin", 0, false);
                *pin_dropped = true;
                return Ok(None);
            }

            let seen = pin.turn_count;
            pin.touch(turn.now, turn.pin_ttl);
            tla_pin_event("Decide", pin.turn_count as i64, true);
            if self.pin_store.compare_and_swap(pin.clone(), seen).await? {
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
                        policy_group: None,
                        paired_model: None,
                        paired_provider: None,
                        candidate_models: turn.request.candidates.models.clone(),
                    }),
                }));
            }
            // CAS lost: emit Upsert for the Spec's failed-CAS step (pc→idle,
            // store unchanged), then retry from Load.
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

fn finish(
    decision: Decision,
    source: TurnSource,
    started: Instant,
    flags: TurnFlags,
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
    }
}

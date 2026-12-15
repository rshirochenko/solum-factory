//! Serving turn-loop orchestrator (force → pin → cost gate → strategy).

mod finish;
mod pin;
#[cfg(test)]
mod tests;
mod tla;

use std::sync::Arc;
use std::time::Instant;

use router_core::{Catalog, Decision, RouteCtx, SessionPinStore, Strategy};
use tracing::{debug, info_span, Instrument};

use crate::cost_gate::apply_cost_gate;
use crate::error::ServingError;
use crate::force::resolve_force_model;
use crate::ordinal_tail_shadow::{compute_ordinal_tail_shadow, OrdinalTailShadow};
use crate::types::{TurnDecision, TurnRequest, TurnSource};

use finish::{finish, resolve_shadow_pin_group};
use tla::TurnFlags;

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
}

//! Escalated floor routing with self-hosted session pin persistence.
//!
//! Mirrors upstream `SessionTurn.RouteEscalated` pin settlement
//! (`weave-os/router@77477db329ac`). Full XGB/LLM floor helpers and
//! subscription-pool reroute are out of scope for Solum.

use router_core::{SessionPin, Strategy};

use crate::error::ServingError;
use crate::session_pins::{
    persist_escalated_session_pin, routing_applied, EscalatedPinContext, PIN_SESSION_TTL,
};
use crate::turn::TurnRouter;
use crate::types::{TurnDecision, TurnRequest};

impl<S: Strategy> TurnRouter<S> {
    /// Route a turn under escalated-floor semantics, then persist a sticky pin
    /// when [`routing_applied`] is true on the served decision.
    ///
    /// Unlike [`Self::route_turn`], sticky early-return is skipped so the
    /// strategy / cost-gate path can apply floor constraints; an existing pin
    /// is still loaded for WriteNew-vs-Refresh selection (upstream `PinFound`).
    pub async fn route_escalated(
        &self,
        mut turn: TurnRequest,
    ) -> Result<TurnDecision, ServingError> {
        let existing = self.load_escalation_pin(&turn).await?;
        let pin_found = existing.as_ref().is_some_and(|p| p.is_fresh(turn.now));

        // Serving owns pin lifecycle for this path; avoid sticky short-circuit.
        turn.request.skip_session_pin = true;
        let decision = self.route_turn(turn.clone()).await?;

        // `route_turn` may already have called maybe_persist_pin
        // (upsert_absent_or_expired). Escalated settlement uses WriteNew/Refresh
        // (full upsert) when floor routing was applied.
        if routing_applied(&decision.decision) && turn.session_pin_enabled {
            if let Some(session_key) = turn.session_key {
                let ttl = if turn.pin_ttl == chrono::Duration::zero() {
                    PIN_SESSION_TTL
                } else {
                    turn.pin_ttl
                };
                let ctx = EscalatedPinContext {
                    installation_id: turn.installation_id,
                    session_key,
                    role: &turn.pin_role,
                    chosen: &decision.decision,
                    now: turn.now,
                    ttl,
                };
                persist_escalated_session_pin(
                    self.pin_store().as_ref(),
                    pin_found,
                    existing.as_ref(),
                    ctx,
                )
                .await?;
            }
        }

        Ok(decision)
    }

    async fn load_escalation_pin(
        &self,
        turn: &TurnRequest,
    ) -> Result<Option<SessionPin>, ServingError> {
        if !turn.session_pin_enabled {
            return Ok(None);
        }
        let Some(session_key) = turn.session_key.as_ref() else {
            return Ok(None);
        };
        Ok(self.pin_store().get(session_key, &turn.pin_role).await?)
    }
}

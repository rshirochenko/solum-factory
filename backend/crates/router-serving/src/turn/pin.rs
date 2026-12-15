//! Sticky session-pin lookup, servability, and persistence.

use router_core::{
    Decision, NewSessionPin, RoutingMetadata, SessionPin, SessionPinMachine, SessionPinStep,
    Strategy,
};
use tracing::debug;

use crate::error::ServingError;
use crate::types::TurnRequest;

use super::tla::tla_pin_event;
use super::TurnRouter;

impl<S: Strategy> TurnRouter<S> {
    pub(super) async fn lookup_sticky_pin(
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

    pub(super) fn pin_still_servable(&self, turn: &TurnRequest, pin: &SessionPin) -> bool {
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

    pub(super) async fn maybe_persist_pin(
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

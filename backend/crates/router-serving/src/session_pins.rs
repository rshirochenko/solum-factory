//! Self-hosted session pin write / refresh helpers.
//!
//! Mirrors upstream `routingpolicy.SessionPins` (`WriteNew` / `Refresh`) used by
//! escalated floor settlement (`weave-os/router@77477db329ac`). Subscription-pool
//! reroute paths are intentionally omitted.

use chrono::{DateTime, Duration, Utc};
use router_core::{Decision, NewSessionPin, SessionPin, SessionPinStore, SESSION_KEY_LEN};
use uuid::Uuid;

use crate::error::ServingError;

/// Sliding TTL used for non-forced session pins (matches Anthropic prompt-cache window).
pub const PIN_SESSION_TTL: Duration = Duration::hours(1);

/// Inputs shared by escalated pin write / refresh.
#[derive(Debug, Clone, Copy)]
pub struct EscalatedPinContext<'a> {
    pub installation_id: Uuid,
    pub session_key: [u8; SESSION_KEY_LEN],
    pub role: &'a str,
    pub chosen: &'a Decision,
    pub now: DateTime<Utc>,
    pub ttl: Duration,
}

/// True when floor routing constrained the decision (upstream `floor.RoutingApplied`).
#[must_use]
pub fn routing_applied(decision: &Decision) -> bool {
    decision
        .metadata
        .as_ref()
        .and_then(|m| m.escalation.as_ref())
        .is_some_and(|e| e.constrained)
}

/// Persist a fresh sticky pin after escalated floor routing (upstream `WriteNew`).
///
/// Skips when `installation_id` is nil (matches upstream).
pub async fn write_new_pin(
    store: &dyn SessionPinStore,
    ctx: EscalatedPinContext<'_>,
) -> Result<(), ServingError> {
    if ctx.installation_id.is_nil() {
        return Ok(());
    }
    let strategy = ctx
        .chosen
        .metadata
        .as_ref()
        .and_then(|m| m.strategy.clone())
        .unwrap_or_else(|| "strategy".into());
    let policy_group = ctx
        .chosen
        .metadata
        .as_ref()
        .and_then(|m| m.policy_group.clone())
        .unwrap_or_default();
    let paired_provider = ctx
        .chosen
        .metadata
        .as_ref()
        .and_then(|m| m.paired_provider.clone())
        .unwrap_or_default();
    let paired_model = ctx
        .chosen
        .metadata
        .as_ref()
        .and_then(|m| m.paired_model.clone())
        .unwrap_or_default();

    let mut pin = SessionPin::new(NewSessionPin {
        session_key: ctx.session_key,
        installation_id: ctx.installation_id,
        provider: ctx.chosen.provider.clone(),
        model: ctx.chosen.model.clone(),
        reason: ctx.chosen.reason.clone(),
        strategy,
        now: ctx.now,
        ttl: ctx.ttl,
    });
    pin.role = ctx.role.to_string();
    pin.effort = ctx.chosen.effort.clone();
    pin.policy_group = policy_group;
    pin.paired_provider = paired_provider.into();
    pin.paired_model = paired_model.into();
    // Collapse band pair when peer equals served model (upstream withoutCollapsedBandPair).
    if pin.paired_model == pin.model {
        pin.paired_provider = Default::default();
        pin.paired_model = Default::default();
    }
    store.upsert(pin).await?;
    Ok(())
}

/// Refresh an existing pin after escalated floor routing on the same model
/// (upstream `Refresh` / `RefreshVotes`).
///
/// Extends `pinned_until` while preserving last-turn token and served-model fields.
/// Skips when `installation_id` is nil.
pub async fn refresh_pin(
    store: &dyn SessionPinStore,
    existing: &SessionPin,
    ctx: EscalatedPinContext<'_>,
) -> Result<(), ServingError> {
    if ctx.installation_id.is_nil() {
        return Ok(());
    }
    let effort = if ctx.chosen.effort.is_empty() && ctx.chosen.model == existing.model {
        existing.effort.clone()
    } else {
        ctx.chosen.effort.clone()
    };
    let strategy = ctx
        .chosen
        .metadata
        .as_ref()
        .and_then(|m| m.strategy.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if existing.strategy.is_empty() {
                "strategy".into()
            } else {
                existing.strategy.clone()
            }
        });
    let policy_group = if existing.policy_group.is_empty() {
        ctx.chosen
            .metadata
            .as_ref()
            .and_then(|m| m.policy_group.clone())
            .unwrap_or_default()
    } else {
        existing.policy_group.clone()
    };

    let mut pin = SessionPin {
        session_key: ctx.session_key,
        role: ctx.role.to_string(),
        installation_id: ctx.installation_id,
        provider: ctx.chosen.provider.clone(),
        model: ctx.chosen.model.clone(),
        effort,
        reason: ctx.chosen.reason.clone(),
        strategy,
        policy_group,
        // Upstream Refresh resets turn_count to 1 (not an increment).
        turn_count: 1,
        pinned_until: ctx.now + ctx.ttl,
        first_pinned_at: existing.first_pinned_at,
        last_seen_at: ctx.now,
        last_input_tokens: existing.last_input_tokens,
        last_output_tokens: existing.last_output_tokens,
        last_served_model: existing.last_served_model.clone(),
        has_ever_switched: existing.has_ever_switched,
        paired_provider: existing.paired_provider.clone(),
        paired_model: existing.paired_model.clone(),
    };
    if pin.paired_model == pin.model {
        pin.paired_provider = Default::default();
        pin.paired_model = Default::default();
    }
    store.upsert(pin).await?;
    Ok(())
}

/// After a successful escalated route with [`routing_applied`], write or refresh
/// the self-hosted session pin (upstream `SessionTurn.RouteEscalated` tail).
pub async fn persist_escalated_session_pin(
    store: &dyn SessionPinStore,
    pin_found: bool,
    existing: Option<&SessionPin>,
    ctx: EscalatedPinContext<'_>,
) -> Result<(), ServingError> {
    if !routing_applied(ctx.chosen) {
        return Ok(());
    }
    let same_target =
        existing.is_some_and(|p| p.model == ctx.chosen.model && p.provider == ctx.chosen.provider);
    if pin_found && same_target {
        if let Some(pin) = existing {
            return refresh_pin(store, pin, ctx).await;
        }
    }
    write_new_pin(store, ctx).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_core::{EscalationDecision, MemorySessionPinStore, RoutingMetadata};
    use std::sync::Arc;

    fn escalated_decision(model: &str, provider: &str) -> Decision {
        Decision {
            provider: provider.into(),
            model: model.into(),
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

    #[test]
    fn routing_applied_requires_constrained_escalation() {
        assert!(!routing_applied(&Decision::new(
            "anthropic",
            "claude-opus-4-5",
            "x"
        )));
        let mut d = escalated_decision("claude-opus-4-5", "anthropic");
        assert!(routing_applied(&d));
        if let Some(m) = d.metadata.as_mut() {
            if let Some(e) = m.escalation.as_mut() {
                e.constrained = false;
            }
        }
        assert!(!routing_applied(&d));
    }

    #[tokio::test]
    async fn write_new_then_refresh_preserves_token_fields() {
        let store = Arc::new(MemorySessionPinStore::new());
        let key = [0xABu8; 16];
        let installation = Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap();
        let role = "default_high";
        let now = DateTime::parse_from_rfc3339("2026-12-14T19:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let decision = escalated_decision("claude-opus-4-5", "anthropic");
        let ctx = EscalatedPinContext {
            installation_id: installation,
            session_key: key,
            role,
            chosen: &decision,
            now,
            ttl: PIN_SESSION_TTL,
        };

        persist_escalated_session_pin(store.as_ref(), false, None, ctx)
            .await
            .unwrap();

        let stored = store.get(&key, role).await.unwrap().expect("pin written");
        assert_eq!(stored.model.as_str(), "claude-opus-4-5");
        assert_eq!(stored.provider.as_str(), "anthropic");
        assert_eq!(stored.turn_count, 1);

        let mut existing = stored.clone();
        existing.last_input_tokens = 4200;
        existing.last_served_model = "gpt-5.6-sol".into();
        store.upsert(existing.clone()).await.unwrap();

        let later = now + Duration::minutes(1);
        let ctx = EscalatedPinContext { now: later, ..ctx };
        persist_escalated_session_pin(store.as_ref(), true, Some(&existing), ctx)
            .await
            .unwrap();

        let refreshed = store.get(&key, role).await.unwrap().expect("pin refreshed");
        assert_eq!(refreshed.model.as_str(), "claude-opus-4-5");
        assert!(refreshed.pinned_until > existing.pinned_until);
        assert_eq!(refreshed.last_input_tokens, 4200);
        assert_eq!(refreshed.last_served_model.as_str(), "gpt-5.6-sol");
        assert_eq!(refreshed.turn_count, 1);
    }

    #[tokio::test]
    async fn nil_installation_skips_persist() {
        let store = Arc::new(MemorySessionPinStore::new());
        let key = [0xCDu8; 16];
        let decision = escalated_decision("claude-opus-4-5", "anthropic");
        let ctx = EscalatedPinContext {
            installation_id: Uuid::nil(),
            session_key: key,
            role: SessionPin::DEFAULT_ROLE,
            chosen: &decision,
            now: Utc::now(),
            ttl: PIN_SESSION_TTL,
        };
        persist_escalated_session_pin(store.as_ref(), false, None, ctx)
            .await
            .unwrap();
        assert!(store
            .get(&key, SessionPin::DEFAULT_ROLE)
            .await
            .unwrap()
            .is_none());
    }
}

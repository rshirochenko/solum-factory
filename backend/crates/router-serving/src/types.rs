use std::collections::HashSet;

use chrono::{DateTime, Utc};
use router_core::{
    Candidates, Decision, Request, SessionPin, Tier, UsdMicros, DEFAULT_PIN_TTL, SESSION_KEY_LEN,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Cost / continuity knobs for one serving turn.
#[derive(Debug, Clone, PartialEq)]
pub struct CostGatePolicy {
    /// 0.0..=1.0 — higher prefers cheaper eligible arms.
    pub cost_sensitivity: f64,
    /// Optional hard cap on estimated turn cost (USD micros).
    pub budget_micros: Option<UsdMicros>,
    /// Tokens used to estimate cost against budget / ranking.
    pub estimated_input_tokens: i64,
    pub estimated_output_tokens: i64,
    /// Soft minimum quality tier; cost gate must not pick below this.
    pub escalation_floor: Tier,
}

impl Default for CostGatePolicy {
    fn default() -> Self {
        Self {
            cost_sensitivity: 0.0,
            budget_micros: None,
            estimated_input_tokens: 1_000,
            estimated_output_tokens: 500,
            escalation_floor: Tier::Unknown,
        }
    }
}

impl CostGatePolicy {
    /// True when cost preference or a budget should reshape the eligible pool.
    pub fn applies(&self) -> bool {
        self.cost_sensitivity > 0.0
            || self.budget_micros.is_some()
            || self.escalation_floor_active()
    }

    pub fn escalation_floor_active(&self) -> bool {
        !matches!(self.escalation_floor, Tier::Unknown)
    }
}

/// Serving-layer turn input (wraps domain [`Request`] + session / cost knobs).
#[derive(Debug, Clone)]
pub struct TurnRequest {
    pub request: Request,
    pub session_key: Option<[u8; SESSION_KEY_LEN]>,
    pub installation_id: Uuid,
    pub pin_role: String,
    /// When true, sticky pins are read/written via [`SessionPinStore`].
    pub session_pin_enabled: bool,
    pub cost: CostGatePolicy,
    pub enabled_providers: Option<HashSet<String>>,
    pub now: DateTime<Utc>,
    pub pin_ttl: chrono::Duration,
}

impl TurnRequest {
    pub fn new(request: Request) -> Self {
        Self {
            request,
            session_key: None,
            installation_id: Uuid::nil(),
            pin_role: SessionPin::DEFAULT_ROLE.to_string(),
            session_pin_enabled: true,
            cost: CostGatePolicy::default(),
            enabled_providers: None,
            now: Utc::now(),
            pin_ttl: DEFAULT_PIN_TTL,
        }
    }

    pub fn candidates(&self) -> &Candidates {
        &self.request.candidates
    }

    pub fn force_model(&self) -> Option<&str> {
        self.request
            .force_model
            .as_deref()
            .filter(|m| !m.is_empty())
    }
}

/// How the turn loop resolved the served model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnSource {
    ForceModel,
    SessionPin,
    CostGate,
    Strategy,
}

/// Final turn decision plus instrumentation fields.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnDecision {
    pub decision: Decision,
    pub source: TurnSource,
    pub sticky_hit: bool,
    pub pin_dropped: bool,
    pub force_honoured: bool,
    pub cost_gate_applied: bool,
    pub route_latency_ms: u64,
    /// Shadow-only ordinal tail observation (never changes the served model).
    pub ordinal_tail_shadow: Option<crate::OrdinalTailShadow>,
}

impl TurnDecision {
    pub fn model(&self) -> &str {
        &self.decision.model
    }

    pub fn provider(&self) -> &str {
        &self.decision.provider
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_gate_policy_applies_only_with_sensitivity_budget_or_floor() {
        assert!(!CostGatePolicy::default().applies());
        assert!(!CostGatePolicy {
            cost_sensitivity: 0.0,
            ..CostGatePolicy::default()
        }
        .applies());
        assert!(CostGatePolicy {
            cost_sensitivity: 0.01,
            ..CostGatePolicy::default()
        }
        .applies());
        assert!(CostGatePolicy {
            budget_micros: Some(UsdMicros::from_raw(1)),
            ..CostGatePolicy::default()
        }
        .applies());
        assert!(CostGatePolicy {
            escalation_floor: Tier::Mid,
            ..CostGatePolicy::default()
        }
        .applies());
    }

    #[test]
    fn escalation_floor_active_requires_known_tier() {
        assert!(!CostGatePolicy::default().escalation_floor_active());
        assert!(CostGatePolicy {
            escalation_floor: Tier::Low,
            ..CostGatePolicy::default()
        }
        .escalation_floor_active());
        assert!(CostGatePolicy {
            escalation_floor: Tier::High,
            ..CostGatePolicy::default()
        }
        .escalation_floor_active());
    }
}

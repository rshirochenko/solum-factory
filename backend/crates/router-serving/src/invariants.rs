//! Runtime invariant checks for production paths.
//!
//! Violations emit structured `tracing` error events (Workers Observability /
//! JSON stdout) and **never panic**. Disable with
//! `ROUTER_FEATURE_RUNTIME_INVARIANTS=0|false|off` (default: enabled).

use router_core::{SessionPin, UsdMicros};
use tracing::error;

#[cfg(test)]
use std::cell::Cell;

/// Stable event name for Workers Observability queries.
pub const INVARIANT_EVENT: &str = "invariant_violation";

#[cfg(test)]
thread_local! {
    static EMIT_COUNT: Cell<usize> = const { Cell::new(0) };
}

/// Named production invariants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invariant {
    /// Session / turn cost budget must be non-negative when present.
    BudgetNonNegative,
    /// Failover attempts must stay within plan length and policy max.
    AttemptsWithinPlan,
    /// Sticky pin provider/model must be consistent and non-empty.
    PinConsistency,
}

impl Invariant {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BudgetNonNegative => "budget_non_negative",
            Self::AttemptsWithinPlan => "attempts_within_plan",
            Self::PinConsistency => "pin_consistency",
        }
    }
}

/// Outcome of an invariant check (never panics).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvariantStatus {
    Ok,
    Violated,
    Disabled,
}

impl InvariantStatus {
    pub fn ok(self) -> bool {
        matches!(self, Self::Ok | Self::Disabled)
    }

    pub fn violated(self) -> bool {
        matches!(self, Self::Violated)
    }
}

/// Whether runtime invariant checks are enabled (default: true).
///
/// Same env key as `router_config::FeatureFlags.runtime_invariants`. Invalid
/// values keep checks **enabled** (fail-safe); only explicit off disables.
#[must_use]
pub fn runtime_invariants_enabled() -> bool {
    match std::env::var("ROUTER_FEATURE_RUNTIME_INVARIANTS") {
        Ok(raw) => !matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        ),
        Err(_) => true,
    }
}

fn emit(invariant: Invariant, detail: &str, fields: &[(&str, String)]) {
    #[cfg(test)]
    EMIT_COUNT.with(|c| c.set(c.get().saturating_add(1)));
    // Low-cardinality structured fields only — no secrets, prompts, or keys.
    let name = invariant.as_str();
    debug_assert!(!name.is_empty());
    error!(
        event = INVARIANT_EVENT,
        invariant = name,
        detail = detail,
        field_count = fields.len(),
        f0_key = fields.first().map(|(k, _)| *k).unwrap_or(""),
        f0_val = fields.first().map(|(_, v)| v.as_str()).unwrap_or(""),
        f1_key = fields.get(1).map(|(k, _)| *k).unwrap_or(""),
        f1_val = fields.get(1).map(|(_, v)| v.as_str()).unwrap_or(""),
        f2_key = fields.get(2).map(|(k, _)| *k).unwrap_or(""),
        f2_val = fields.get(2).map(|(_, v)| v.as_str()).unwrap_or(""),
        "runtime invariant violated"
    );
}

/// Budget micros (when set) must never be negative.
pub fn check_budget_non_negative(budget_micros: Option<UsdMicros>) -> InvariantStatus {
    if !runtime_invariants_enabled() {
        return InvariantStatus::Disabled;
    }
    match budget_micros {
        Some(v) if v.as_i64() < 0 => {
            emit(
                Invariant::BudgetNonNegative,
                "budget_micros is negative",
                &[("budget_micros", v.as_i64().to_string())],
            );
            InvariantStatus::Violated
        }
        _ => InvariantStatus::Ok,
    }
}

/// Failover attempt index / count must stay within plan + policy bounds.
///
/// `attempt_count` is the number of attempts already recorded (1-based after a
/// dispatch). `plan_len` is the ordered candidate count. `max_attempts` is the
/// policy cap before [`crate::attempt_budget`] clamping.
pub fn check_attempts_within_plan(
    attempt_count: usize,
    plan_len: usize,
    max_attempts: usize,
) -> InvariantStatus {
    if !runtime_invariants_enabled() {
        return InvariantStatus::Disabled;
    }
    let budget = crate::attempt_budget(max_attempts, plan_len);
    if attempt_count > budget || attempt_count > plan_len {
        emit(
            Invariant::AttemptsWithinPlan,
            "attempt_count exceeds plan or policy budget",
            &[
                ("attempt_count", attempt_count.to_string()),
                ("plan_len", plan_len.to_string()),
                ("attempt_budget", budget.to_string()),
            ],
        );
        return InvariantStatus::Violated;
    }
    InvariantStatus::Ok
}

/// Sticky pin must have non-empty provider/model and matching last_served_model
/// when a serve has already been recorded.
pub fn check_pin_consistency(pin: &SessionPin) -> InvariantStatus {
    if !runtime_invariants_enabled() {
        return InvariantStatus::Disabled;
    }
    if pin.provider.is_empty() || pin.model.is_empty() {
        emit(
            Invariant::PinConsistency,
            "pin provider or model is empty",
            &[
                ("provider_empty", pin.provider.is_empty().to_string()),
                ("model_empty", pin.model.is_empty().to_string()),
            ],
        );
        return InvariantStatus::Violated;
    }
    if !pin.last_served_model.is_empty() && pin.last_served_model != pin.model {
        emit(
            Invariant::PinConsistency,
            "last_served_model diverges from pin.model",
            &[
                ("model", pin.model.as_str().to_string()),
                (
                    "last_served_model",
                    pin.last_served_model.as_str().to_string(),
                ),
                ("provider", pin.provider.as_str().to_string()),
            ],
        );
        return InvariantStatus::Violated;
    }
    if pin.turn_count < 0 {
        emit(
            Invariant::PinConsistency,
            "turn_count is negative",
            &[("turn_count", pin.turn_count.to_string())],
        );
        return InvariantStatus::Violated;
    }
    InvariantStatus::Ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use router_core::{ModelId, ProviderId};
    use std::sync::Mutex;
    use uuid::Uuid;

    /// Serializes tests that read/write `ROUTER_FEATURE_RUNTIME_INVARIANTS`.
    /// `std::env::set_var` is process-global; parallel `cargo test` threads
    /// otherwise race and see `Disabled` in unrelated assertions.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn sample_pin() -> SessionPin {
        SessionPin {
            session_key: [1u8; 16],
            role: SessionPin::DEFAULT_ROLE.into(),
            installation_id: Uuid::nil(),
            provider: ProviderId::new("anthropic"),
            model: ModelId::new("claude-haiku-4-5"),
            effort: String::new(),
            reason: "test".into(),
            strategy: "stub".into(),
            policy_group: String::new(),
            turn_count: 1,
            pinned_until: Utc::now(),
            first_pinned_at: Utc::now(),
            last_seen_at: Utc::now(),
            last_input_tokens: 0,
            last_output_tokens: 0,
            last_served_model: ModelId::new("claude-haiku-4-5"),
            has_ever_switched: false,
            paired_provider: ProviderId::default(),
            paired_model: ModelId::default(),
        }
    }

    #[test]
    fn invariant_as_str_names_are_stable() {
        assert_eq!(Invariant::BudgetNonNegative.as_str(), "budget_non_negative");
        assert_eq!(
            Invariant::AttemptsWithinPlan.as_str(),
            "attempts_within_plan"
        );
        assert_eq!(Invariant::PinConsistency.as_str(), "pin_consistency");
        for inv in [
            Invariant::BudgetNonNegative,
            Invariant::AttemptsWithinPlan,
            Invariant::PinConsistency,
        ] {
            assert!(!inv.as_str().is_empty());
            assert_ne!(inv.as_str(), "xyzzy");
        }
    }

    #[test]
    fn invariant_status_predicates() {
        assert!(InvariantStatus::Ok.ok());
        assert!(InvariantStatus::Disabled.ok());
        assert!(!InvariantStatus::Violated.ok());
        assert!(InvariantStatus::Violated.violated());
        assert!(!InvariantStatus::Ok.violated());
        assert!(!InvariantStatus::Disabled.violated());
    }

    #[test]
    fn budget_ok_when_none_or_nonneg() {
        let _guard = ENV_LOCK.lock().unwrap();
        assert_eq!(check_budget_non_negative(None), InvariantStatus::Ok);
        assert_eq!(
            check_budget_non_negative(Some(UsdMicros::ZERO)),
            InvariantStatus::Ok
        );
        assert_eq!(
            check_budget_non_negative(Some(UsdMicros::from_raw(42))),
            InvariantStatus::Ok
        );
    }

    #[test]
    fn budget_violated_when_negative() {
        let _guard = ENV_LOCK.lock().unwrap();
        let before = EMIT_COUNT.with(Cell::get);
        assert!(check_budget_non_negative(Some(UsdMicros::from_raw(-1))).violated());
        assert!(EMIT_COUNT.with(Cell::get) > before);
    }

    #[test]
    fn attempts_within_plan_ok() {
        let _guard = ENV_LOCK.lock().unwrap();
        assert_eq!(check_attempts_within_plan(1, 3, 3), InvariantStatus::Ok);
        assert_eq!(check_attempts_within_plan(3, 3, 5), InvariantStatus::Ok);
    }

    #[test]
    fn attempts_within_plan_violated() {
        let _guard = ENV_LOCK.lock().unwrap();
        assert!(check_attempts_within_plan(4, 3, 5).violated());
        assert!(check_attempts_within_plan(4, 10, 3).violated());
    }

    #[test]
    fn pin_consistency_ok() {
        let _guard = ENV_LOCK.lock().unwrap();
        assert_eq!(check_pin_consistency(&sample_pin()), InvariantStatus::Ok);
    }

    #[test]
    fn pin_consistency_empty_provider() {
        let _guard = ENV_LOCK.lock().unwrap();
        let mut pin = sample_pin();
        pin.provider = ProviderId::default();
        assert!(check_pin_consistency(&pin).violated());
    }

    #[test]
    fn pin_consistency_diverged_last_served() {
        let _guard = ENV_LOCK.lock().unwrap();
        let mut pin = sample_pin();
        pin.last_served_model = ModelId::new("other-model");
        assert!(check_pin_consistency(&pin).violated());
    }

    #[test]
    fn pin_consistency_negative_turn_count() {
        let _guard = ENV_LOCK.lock().unwrap();
        let mut pin = sample_pin();
        pin.turn_count = -1;
        assert!(check_pin_consistency(&pin).violated());
    }

    #[test]
    fn pin_consistency_zero_turn_count_ok() {
        let _guard = ENV_LOCK.lock().unwrap();
        // Distinguishes `< 0` from `<= 0` mutants.
        let mut pin = sample_pin();
        pin.turn_count = 0;
        assert_eq!(check_pin_consistency(&pin), InvariantStatus::Ok);
    }

    #[test]
    fn disable_flag_returns_disabled_status() {
        let _guard = ENV_LOCK.lock().unwrap();
        let prev = std::env::var("ROUTER_FEATURE_RUNTIME_INVARIANTS").ok();
        std::env::set_var("ROUTER_FEATURE_RUNTIME_INVARIANTS", "false");
        assert_eq!(
            check_budget_non_negative(Some(UsdMicros::from_raw(-1))),
            InvariantStatus::Disabled
        );
        // Empty / whitespace still enables (fail-safe); only explicit off disables.
        std::env::set_var("ROUTER_FEATURE_RUNTIME_INVARIANTS", "");
        assert!(runtime_invariants_enabled());
        std::env::set_var("ROUTER_FEATURE_RUNTIME_INVARIANTS", "   ");
        assert!(runtime_invariants_enabled());
        match prev {
            Some(v) => std::env::set_var("ROUTER_FEATURE_RUNTIME_INVARIANTS", v),
            None => std::env::remove_var("ROUTER_FEATURE_RUNTIME_INVARIANTS"),
        }
    }
}

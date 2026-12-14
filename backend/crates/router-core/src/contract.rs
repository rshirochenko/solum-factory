//! Design-by-contract helpers shared by debug builds, unit tests, and Kani.
//!
//! Predicates live here so production helpers can:
//! - `debug_assert!` / test `assert!` the same boolean in normal builds
//! - reuse the predicate in `#[cfg_attr(kani, kani::requires|ensures(...))]`
//!
//! Kani function-contracts are attribute-based on the callee; these helpers are
//! the runtime/debug twin and must not call `kani::assume` (that would fight
//! `proof_for_contract` harnesses).

/// Assert a precondition in debug builds and tests (no-op in release / under Kani).
#[inline(always)]
#[track_caller]
pub fn requires(cond: bool, msg: &'static str) {
    #[cfg(not(kani))]
    {
        debug_assert!(cond, "precondition violated: {msg}");
    }
    let _ = (cond, msg);
}

/// Assert a postcondition in debug builds and tests (no-op under Kani).
#[inline(always)]
#[track_caller]
pub fn ensures(cond: bool, msg: &'static str) {
    #[cfg(not(kani))]
    {
        debug_assert!(cond, "postcondition violated: {msg}");
    }
    let _ = (cond, msg);
}

/// Assert an invariant in debug builds and tests (no-op under Kani).
#[inline(always)]
#[track_caller]
pub fn invariant(cond: bool, msg: &'static str) {
    #[cfg(not(kani))]
    {
        debug_assert!(cond, "invariant violated: {msg}");
    }
    let _ = (cond, msg);
}

/// Named contracts for catalog / pricing helpers (mirrored by Kani attrs).
pub mod pricing {
    /// `usd_to_micros` never returns a negative micros quantity.
    #[inline(always)]
    pub const fn usd_to_micros_post(result: i64) -> bool {
        result >= 0
    }

    /// `add_cost_micros` requires non-negative addends.
    #[inline(always)]
    pub const fn add_cost_micros_pre(a: i64, b: i64) -> bool {
        a >= 0 && b >= 0
    }

    /// Saturating sum of non-negative micros stays non-negative.
    #[inline(always)]
    pub const fn add_cost_micros_post(result: i64) -> bool {
        result >= 0
    }
}

/// Named contracts for failover attempt budgeting (mirrored by Kani attrs).
pub mod failover {
    /// Policy max attempts is clamped to at least one dispatch.
    #[inline(always)]
    pub const fn normalize_max_attempts_post(result: usize) -> bool {
        result >= 1
    }

    /// Attempt budget never exceeds plan length or normalized max.
    #[inline(always)]
    pub const fn attempt_budget_post(
        result: usize,
        max_attempts: usize,
        candidate_count: usize,
    ) -> bool {
        let normalized = if max_attempts == 0 { 1 } else { max_attempts };
        result <= candidate_count && result <= normalized
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pricing_posts_hold_on_examples() {
        requires(true, "ok");
        ensures(pricing::usd_to_micros_post(0), "zero ok");
        ensures(pricing::usd_to_micros_post(1), "pos ok");
        assert!(!pricing::usd_to_micros_post(-1));
        assert!(pricing::add_cost_micros_pre(0, 0));
        assert!(!pricing::add_cost_micros_pre(-1, 0));
        assert!(!pricing::add_cost_micros_pre(0, -1));
        ensures(pricing::add_cost_micros_post(0), "sum ok");
        assert!(!pricing::add_cost_micros_post(-1));
        invariant(true, "ok");
    }

    #[test]
    #[should_panic(expected = "precondition violated")]
    fn requires_panics_on_false() {
        requires(false, "boom");
    }

    #[test]
    #[should_panic(expected = "postcondition violated")]
    fn ensures_panics_on_false() {
        ensures(false, "boom");
    }

    #[test]
    #[should_panic(expected = "invariant violated")]
    fn invariant_panics_on_false() {
        invariant(false, "boom");
    }

    #[test]
    fn failover_posts_hold_on_examples() {
        assert!(failover::normalize_max_attempts_post(1));
        assert!(!failover::normalize_max_attempts_post(0));
        assert!(failover::attempt_budget_post(2, 3, 5));
        assert!(!failover::attempt_budget_post(4, 3, 5));
        assert!(!failover::attempt_budget_post(2, 0, 5));
        assert!(failover::attempt_budget_post(1, 0, 5));
    }
}

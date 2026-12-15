use router_core::contract;

use super::error::AttemptError;

/// Default maximum dispatch attempts (primary + fallbacks + rescue).
pub const DEFAULT_MAX_FAILOVER_ATTEMPTS: usize = 3;

/// Clamp a raw max-attempts knob to at least one dispatch.
#[cfg_attr(kani, kani::requires(true))]
#[cfg_attr(kani, kani::ensures(|result| *result >= 1))]
pub fn normalize_max_attempts(max_attempts: usize) -> usize {
    let result = max_attempts.max(1);
    contract::ensures(
        contract::failover::normalize_max_attempts_post(result),
        "normalize_max_attempts >= 1",
    );
    result
}

/// How many candidates the executor may try: `min(policy, plan length)`.
#[cfg_attr(kani, kani::requires(true))]
#[cfg_attr(
    kani,
    kani::ensures(|result| {
        *result <= candidate_count && *result <= normalize_max_attempts(max_attempts)
    })
)]
pub fn attempt_budget(max_attempts: usize, candidate_count: usize) -> usize {
    let result = normalize_max_attempts(max_attempts).min(candidate_count);
    contract::ensures(
        contract::failover::attempt_budget_post(result, max_attempts, candidate_count),
        "attempt_budget within plan and policy",
    );
    result
}

/// Classify an HTTP status for failover eligibility (pure; total on `u16`).
pub fn classify_status(status: u16) -> FailoverClass {
    match status {
        429 | 408 | 500..=599 => FailoverClass::Retryable,
        400 | 401 | 403 => FailoverClass::NonRetryable,
        402 | 404..=407 | 409..=499 => FailoverClass::NonRetryable,
        _ => FailoverClass::NonRetryable,
    }
}

/// Classification of a dispatch failure for failover eligibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailoverClass {
    /// May try the next eligible candidate / provider.
    Retryable,
    /// Stop immediately (client/auth/validation errors).
    NonRetryable,
}

/// Policy knobs for failover classification and attempt budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailoverPolicy {
    /// Hard cap on dispatch attempts (including primary).
    pub max_attempts: usize,
}

impl Default for FailoverPolicy {
    fn default() -> Self {
        Self {
            max_attempts: DEFAULT_MAX_FAILOVER_ATTEMPTS,
        }
    }
}

impl FailoverPolicy {
    pub fn new(max_attempts: usize) -> Self {
        Self {
            max_attempts: normalize_max_attempts(max_attempts),
        }
    }

    /// Classify an HTTP status for failover.
    ///
    /// Retryable: 429, 5xx, and gateway-ish timeouts represented as 408/504.
    /// Non-retryable: 400, 401, 403, and other 4xx.
    pub fn classify_status(&self, status: u16) -> FailoverClass {
        classify_status(status)
    }

    /// Classify a typed [`AttemptError`].
    pub fn classify_error(&self, error: &AttemptError) -> FailoverClass {
        match error {
            AttemptError::Status { status, .. } => self.classify_status(*status),
            AttemptError::Timeout | AttemptError::Network(_) => FailoverClass::Retryable,
            AttemptError::Committed | AttemptError::Other(_) => FailoverClass::NonRetryable,
        }
    }

    pub fn is_retryable_status(&self, status: u16) -> bool {
        matches!(self.classify_status(status), FailoverClass::Retryable)
    }

    pub fn is_retryable_error(&self, error: &AttemptError) -> bool {
        matches!(self.classify_error(error), FailoverClass::Retryable)
    }
}

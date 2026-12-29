//! Same-binding retry wall-clock budget (upstream dispatch #3209).
//!
//! The 10-second budget for *starting* same-target retries begins before the
//! binding's initial `Prepare`, not after the first upstream attempt. Each
//! retry is rejected after `Prepare` when the deadline has passed; selected
//! backoff delays must leave room to start the next attempt before the deadline.

use std::time::{Duration, Instant};

/// Wall-clock budget for starting same-binding retries (upstream `sameBindingRetryBudget`).
pub const SAME_BINDING_RETRY_BUDGET: Duration = Duration::from_secs(10);

/// Deadline for starting same-binding retries, anchored at binding entry (before prepare).
#[must_use]
pub fn retry_deadline(start: Instant) -> Instant {
    start + SAME_BINDING_RETRY_BUDGET
}

/// True when this is a same-binding retry attempt that may not start (deadline reached).
///
/// Matches upstream `sb > 0 && !started.Before(retryDeadline)`.
#[must_use]
pub fn retry_expired(same_binding_retry: u32, now: Instant, deadline: Instant) -> bool {
    same_binding_retry > 0 && now >= deadline
}

/// Whether a proposed retry delay can be honored before the deadline.
///
/// Mirrors `sameBindingRetryDelay`: `remaining > 0 && delay < remaining` (strict).
#[must_use]
pub fn accept_retry_delay(delay: Duration, now: Instant, deadline: Instant) -> bool {
    let remaining = deadline.saturating_duration_since(now);
    // Strict: delay must leave a positive gap before the deadline (delay == remaining is rejected).
    !remaining.is_zero() && delay < remaining
}

/// Whether a sleep of `delay` may begin without already exceeding the budget.
///
/// Matches `waitBeforeRetry` pre-sleep guard: `remaining > 0 && delay < remaining`.
#[must_use]
pub fn wait_fits_before_deadline(delay: Duration, now: Instant, deadline: Instant) -> bool {
    accept_retry_delay(delay, now, deadline)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn deadline_is_ten_seconds_from_binding_start_before_prepare() {
        let start = Instant::now();
        let deadline = retry_deadline(start);
        assert_eq!(deadline, start + SAME_BINDING_RETRY_BUDGET);
        assert!(accept_retry_delay(
            Duration::from_millis(250),
            start,
            deadline
        ));
    }

    #[test]
    fn retry_expired_after_prepare_when_budget_consumed() {
        let start = Instant::now();
        let deadline = retry_deadline(start);
        let after_budget = start + SAME_BINDING_RETRY_BUDGET;
        assert!(!retry_expired(0, after_budget, deadline));
        assert!(retry_expired(1, after_budget, deadline));
        assert!(retry_expired(
            1,
            after_budget + Duration::from_nanos(1),
            deadline
        ));
    }

    #[test]
    fn delay_that_would_not_leave_time_to_start_is_rejected() {
        let start = Instant::now();
        let deadline = retry_deadline(start);
        let now = start + Duration::from_millis(9900);
        assert!(!accept_retry_delay(
            Duration::from_millis(250),
            now,
            deadline
        ));
        assert!(!wait_fits_before_deadline(
            Duration::from_millis(250),
            now,
            deadline
        ));
        assert!(!accept_retry_delay(
            Duration::from_millis(250),
            start + Duration::from_millis(9750),
            deadline
        ));
    }

    #[test]
    fn delay_that_fits_is_accepted() {
        let start = Instant::now();
        let deadline = retry_deadline(start);
        let now = start + Duration::from_millis(9749);
        assert!(accept_retry_delay(
            Duration::from_millis(250),
            now,
            deadline
        ));
        assert!(wait_fits_before_deadline(
            Duration::from_millis(250),
            now,
            deadline
        ));
        let early = start + Duration::from_secs(3);
        assert!(accept_retry_delay(Duration::from_secs(4), early, deadline));
    }

    #[test]
    fn delay_equal_to_remaining_is_rejected() {
        let start = Instant::now();
        let deadline = retry_deadline(start);
        // remaining == 100ms; delay == 100ms must not start (strict <).
        let now = deadline - Duration::from_millis(100);
        assert!(!accept_retry_delay(
            Duration::from_millis(100),
            now,
            deadline
        ));
        assert!(!accept_retry_delay(Duration::ZERO, deadline, deadline));
    }
}

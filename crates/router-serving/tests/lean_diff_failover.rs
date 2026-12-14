//! Differential table vs Lean `Router.Failover` (`proofs/lean/Router/Failover.lean`).

use router_serving::{FailoverClass, FailoverPolicy};

#[test]
fn lean_diff_classify_status_table() {
    let policy = FailoverPolicy::default();
    let cases: &[(u16, FailoverClass)] = &[
        (429, FailoverClass::Retryable),
        (408, FailoverClass::Retryable),
        (503, FailoverClass::Retryable),
        (500, FailoverClass::Retryable),
        (599, FailoverClass::Retryable),
        (400, FailoverClass::NonRetryable),
        (401, FailoverClass::NonRetryable),
        (403, FailoverClass::NonRetryable),
        (404, FailoverClass::NonRetryable),
        (200, FailoverClass::NonRetryable),
        (0, FailoverClass::NonRetryable),
    ];
    for &(status, expected) in cases {
        assert_eq!(
            policy.classify_status(status),
            expected,
            "status {status}"
        );
    }
}

#[test]
fn lean_normalize_max_attempts_ge_one() {
    assert_eq!(FailoverPolicy::new(0).max_attempts, 1);
    assert_eq!(FailoverPolicy::new(3).max_attempts, 3);
}

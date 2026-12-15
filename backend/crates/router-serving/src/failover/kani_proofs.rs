use super::*;

#[kani::proof]
fn normalize_max_attempts_ge_one() {
    let n: usize = kani::any();
    assert!(normalize_max_attempts(n) >= 1);
}

#[kani::proof_for_contract(normalize_max_attempts)]
fn check_normalize_max_attempts_contract() {
    let _ = normalize_max_attempts(kani::any());
}

#[kani::proof]
fn attempt_budget_within_plan() {
    let max_attempts: usize = kani::any();
    let candidate_count: usize = kani::any();
    let budget = attempt_budget(max_attempts, candidate_count);
    assert!(budget <= candidate_count);
    assert!(budget <= normalize_max_attempts(max_attempts));
}

#[kani::proof_for_contract(attempt_budget)]
fn check_attempt_budget_contract() {
    let _ = attempt_budget(kani::any(), kani::any());
}

#[kani::proof]
fn classify_status_is_total() {
    let status: u16 = kani::any();
    let class = classify_status(status);
    match class {
        FailoverClass::Retryable | FailoverClass::NonRetryable => {}
    }
}

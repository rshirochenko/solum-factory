use super::*;

#[kani::proof]
fn usd_to_micros_never_negative() {
    let usd: f64 = kani::any();
    // f64 multiply/round is only partially modeled; the clamp still holds
    // for every bit-pattern Kani explores.
    let micros = usd_to_micros(usd);
    assert!(micros >= 0);
}

#[kani::proof_for_contract(usd_to_micros)]
fn check_usd_to_micros_contract() {
    let usd: f64 = kani::any();
    let _ = usd_to_micros(usd);
}

#[kani::proof]
fn add_cost_micros_nonneg_when_inputs_nonneg() {
    let a: i64 = kani::any();
    let b: i64 = kani::any();
    kani::assume(a >= 0);
    kani::assume(b >= 0);
    let sum = add_cost_micros(a, b);
    assert!(sum >= 0);
    assert!(sum >= a);
    assert!(sum >= b);
}

#[kani::proof_for_contract(add_cost_micros)]
fn check_add_cost_micros_contract() {
    let a: i64 = kani::any();
    let b: i64 = kani::any();
    let _ = add_cost_micros(a, b);
}

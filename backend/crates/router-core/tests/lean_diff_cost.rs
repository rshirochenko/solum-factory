//! Differential table vs Lean `Router.Cost` (`factory/proofs/lean/Router/Cost.lean`).
//! Sync: update when Lean `diff_*` theorems or `usd_to_micros` / pricing change.

use router_core::{usd_to_micros, Pricing};

#[test]
fn lean_diff_input_1m_at_1usd() {
    // Lean: `tokenCostMicros 1 1_000_000 = 1_000_000`
    let price = Pricing::new(1.0, 5.0);
    assert_eq!(price.input_cost_micros(1_000_000), 1_000_000);
    assert_eq!(price.output_cost_micros(1_000_000), 5_000_000);
}

#[test]
fn lean_diff_estimate_rates_1_and_5() {
    // Lean: `estimateTurnCostMicros 1 5 1e6 1e6 = 6_000_000`
    let price = Pricing::new(1.0, 5.0);
    let estimate = price.input_cost_micros(1_000_000) + price.output_cost_micros(1_000_000);
    assert_eq!(estimate, 6_000_000);
}

#[test]
fn lean_usd_to_micros_nonneg_and_zero_clamp() {
    assert_eq!(usd_to_micros(-1.0), 0);
    assert_eq!(usd_to_micros(f64::NAN), 0);
    assert_eq!(usd_to_micros(1.0), 1_000_000);
}

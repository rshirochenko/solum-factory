//! Differential table vs Lean `Router.Hmm` (`factory/proofs/lean/Router/Hmm.lean`).
//! Unit100 in Lean ↔ f64 in Rust (`effective_alpha` clamps).

use router_hmm::effective_alpha;

#[test]
fn lean_diff_effective_alpha_table() {
    // Lean Unit100: (100,0)→95, (0,0)→5, (100,100)→45
    assert!((effective_alpha(1.0, 0.0) - 0.95).abs() < 1e-9);
    assert!((effective_alpha(0.0, 0.0) - 0.05).abs() < 1e-9);
    assert!((effective_alpha(1.0, 1.0) - 0.45).abs() < 1e-9);
}

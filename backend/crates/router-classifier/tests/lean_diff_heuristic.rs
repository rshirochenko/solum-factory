//! Differential table vs Lean `Router.Classifier` (`factory/proofs/lean/Router/Classifier.lean`).

use router_classifier::{classify_features, ClassificationFacts, ClassifyRequest, ComplexityTier};

#[test]
fn lean_diff_short_chat_confidence() {
    // Lean: confidenceScore true 2 true false = 70 (Unit100) → 0.70
    let facts = classify_features(&ClassifyRequest::from_prompt("hi"));
    assert_eq!(facts.task_domain, "chat");
    assert!(
        (facts.confidence - 0.70).abs() < 1e-9,
        "{}",
        facts.confidence
    );
}

#[test]
fn lean_diff_low_cost_sensitivity() {
    // Lean: costSensitivity .low = 75 → 0.75
    let facts: ClassificationFacts = classify_features(&ClassifyRequest::from_prompt("hi there"));
    assert_eq!(facts.complexity, ComplexityTier::Low);
    assert!((facts.cost_sensitivity - 0.75).abs() < 1e-9);
}

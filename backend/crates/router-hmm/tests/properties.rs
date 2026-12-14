//! Property tests for HMM selection scoring invariants.
//!
//! Raise case count with `PROPTEST_CASES` (default 256).

use proptest::prelude::*;
use router_classifier::{ClassificationFacts, ComplexityTier};
use router_core::{filter_candidates, Catalog, FilterRequest, Pricing, StaticCatalog, Tier};
use router_hmm::{effective_alpha, score_components, select_arm};

fn finite_unit() -> impl Strategy<Value = f64> {
    prop::num::f64::NORMAL.prop_map(|x| {
        if !x.is_finite() {
            0.0
        } else {
            x.abs().fract().min(1.0)
        }
    })
}

fn any_complexity() -> impl Strategy<Value = ComplexityTier> {
    prop_oneof![
        Just(ComplexityTier::Low),
        Just(ComplexityTier::Mid),
        Just(ComplexityTier::High),
    ]
}

fn facts_strategy() -> impl Strategy<Value = ClassificationFacts> {
    (
        any_complexity(),
        finite_unit(),
        finite_unit(),
        finite_unit(),
    )
        .prop_map(
            |(complexity, cost, latency, confidence)| ClassificationFacts {
                task_domain: "chat".into(),
                complexity,
                cost_sensitivity: cost,
                latency_sensitivity: latency,
                confidence,
            },
        )
}

proptest! {
    /// effective_alpha is always clamped into [0.05, 0.95] for finite inputs.
    #[test]
    fn effective_alpha_clamped(
        quality_bias in -10.0f64..10.0,
        cost_sensitivity in -10.0f64..10.0,
    ) {
        let alpha = effective_alpha(quality_bias, cost_sensitivity);
        prop_assert!(alpha.is_finite());
        prop_assert!((0.05..=0.95).contains(&alpha));
    }

    /// Score component axes stay in [0, 1] (price when max_price > 0).
    #[test]
    fn score_components_normalized(
        facts in facts_strategy(),
        quality_bias in finite_unit(),
        input_usd in 0.0f64..500.0,
        output_usd in 0.0f64..500.0,
        max_price in 1e-6f64..2000.0,
    ) {
        let catalog = StaticCatalog;
        let model = catalog.models().first().expect("catalog non-empty");
        let price = Pricing::new(input_usd, output_usd);
        let components = score_components(model, &price, &facts, quality_bias, max_price);
        prop_assert!((0.0..=1.0).contains(&components.quality));
        prop_assert!((0.0..=1.0).contains(&components.price));
        prop_assert!((0.0..=1.0).contains(&components.latency));
        prop_assert!(components.total.is_finite());
    }

    /// select_arm is deterministic and never returns a hard/automatic excluded model.
    #[test]
    fn select_arm_deterministic_and_eligible(
        facts in facts_strategy(),
        quality_bias in finite_unit(),
    ) {
        let catalog = StaticCatalog;
        let candidates = filter_candidates(&catalog, &FilterRequest::default());
        let a = select_arm(&catalog, &candidates, &facts, quality_bias);
        let b = select_arm(&catalog, &candidates, &facts, quality_bias);
        prop_assert_eq!(&a, &b);
        if let Ok(arm) = a {
            prop_assert!(candidates.hard_filter_violation(&arm.model).is_none());
            prop_assert!(!candidates.automatically_excludes(&arm.model));
            prop_assert!(catalog.by_id(&arm.model).is_some());
        }
    }

    /// target_tier mapping stays in the three catalog tiers.
    #[test]
    fn target_tier_covers_complexity(complexity in any_complexity()) {
        let tier = router_hmm::target_tier(complexity);
        prop_assert!(matches!(tier, Tier::Low | Tier::Mid | Tier::High));
    }
}

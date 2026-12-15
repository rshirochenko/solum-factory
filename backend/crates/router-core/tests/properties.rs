//! Property tests for pricing micros and candidate filter invariants.
//!
//! Raise case count with `PROPTEST_CASES` (default 256).

use proptest::prelude::*;
use router_core::{
    filter_candidates, usd_to_micros, Catalog, FilterRequest, Pricing, StaticCatalog,
};

proptest! {
    /// Non-finite or negative USD maps to 0 micros; finite non-negative stays non-negative.
    #[test]
    fn usd_to_micros_sign_and_nan(usd in prop::num::f64::ANY) {
        let micros = usd_to_micros(usd);
        if !usd.is_finite() || usd < 0.0 {
            prop_assert_eq!(micros, 0);
        } else {
            prop_assert!(micros >= 0);
        }
    }

    /// Costs for non-negative finite rates and non-negative tokens are never negative.
    #[test]
    fn pricing_costs_non_negative(
        input_usd in 0.0f64..1_000.0,
        output_usd in 0.0f64..1_000.0,
        tokens in 0i64..10_000_000,
    ) {
        let price = Pricing::new(input_usd, output_usd);
        prop_assert!(price.input_cost_micros(tokens) >= 0);
        prop_assert!(price.output_cost_micros(tokens) >= 0);
    }

    /// Filtered candidates never include hard-excluded or capability-ineligible ids.
    #[test]
    fn filter_respects_exclusions(
        exclude_idx in prop::collection::vec(0usize..32, 0..4),
        require_images in any::<bool>(),
        require_tools in any::<bool>(),
    ) {
        let catalog = StaticCatalog;
        let all_ids: Vec<String> = catalog.models().iter().map(|m| m.id.clone()).collect();
        let exclude: Vec<String> = exclude_idx
            .into_iter()
            .filter_map(|i| all_ids.get(i % all_ids.len()).cloned())
            .collect();
        let req = FilterRequest {
            installation_excluded_models: exclude.clone(),
            require_images,
            require_tools,
            ..FilterRequest::default()
        };
        let candidates = filter_candidates(&catalog, &req);
        for id in &candidates.models {
            prop_assert!(!exclude.iter().any(|e| e == id));
            prop_assert!(candidates.hard_filter_violation(id).is_none());
            let model = catalog.by_id(id).expect("catalog id");
            if require_images {
                prop_assert!(model.capabilities.supports_images);
            }
            if require_tools {
                prop_assert!(model.capabilities.supports_tools);
            }
        }
    }

    /// Pricing JSON encode → decode → encode is idempotent (Value-stable).
    #[test]
    fn pricing_serde_roundtrip(
        input_usd in -1.0f64..1_000.0,
        output_usd in -1.0f64..1_000.0,
        cache in 0.0f64..2.0,
    ) {
        let price = Pricing {
            input_usd_per_1m: input_usd,
            output_usd_per_1m: output_usd,
            cache_read_multiplier: cache,
            long_context: None,
        };
        let once = serde_json::to_value(&price).expect("serialize");
        let back: Pricing = serde_json::from_value(once.clone()).expect("deserialize");
        let twice = serde_json::to_value(&back).expect("re-serialize");
        prop_assert_eq!(once, twice);
    }
}

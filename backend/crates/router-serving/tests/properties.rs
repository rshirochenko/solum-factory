//! Property tests for cost gate and failover attempt-budget invariants.
//!
//! Raise case count with `PROPTEST_CASES` (default 256).

use proptest::prelude::*;
use router_core::{
    filter_candidates, Catalog, FilterRequest, Request, StaticCatalog, Tier, UsdMicros,
};
use router_serving::{
    apply_cost_gate, AttemptError, CostGatePolicy, FailoverClass, FailoverPolicy, TurnRequest,
};

fn any_tier() -> impl Strategy<Value = Tier> {
    prop_oneof![
        Just(Tier::Unknown),
        Just(Tier::Low),
        Just(Tier::Mid),
        Just(Tier::High),
    ]
}

fn policy_strategy() -> impl Strategy<Value = CostGatePolicy> {
    (
        0.0f64..1.0,
        any_tier(),
        prop::option::of(0i64..50_000_000),
        1i64..100_000,
        1i64..50_000,
    )
        .prop_map(
            |(
                cost_sensitivity,
                escalation_floor,
                budget_micros,
                estimated_input_tokens,
                estimated_output_tokens,
            )| {
                CostGatePolicy {
                    cost_sensitivity,
                    escalation_floor,
                    budget_micros: budget_micros.map(UsdMicros::from_raw),
                    estimated_input_tokens,
                    estimated_output_tokens,
                }
            },
        )
}

fn tier_rank(tier: Tier) -> i32 {
    match tier {
        Tier::Unknown => 0,
        Tier::Low => 1,
        Tier::Mid => 2,
        Tier::High => 3,
    }
}

proptest! {
    /// When a budget is set, every kept candidate's estimated cost is ≤ budget.
    #[test]
    fn cost_gate_respects_budget(policy in policy_strategy()) {
        let catalog = StaticCatalog;
        let candidates = filter_candidates(&catalog, &FilterRequest::default());
        let mut turn = TurnRequest::new(Request {
            candidates: candidates.clone(),
            ..Request::default()
        });
        turn.cost = policy.clone();
        let out = apply_cost_gate(&catalog, &turn, &candidates);
        if let Some(budget) = policy.budget_micros {
            for id in &out.candidates.models {
                let model = catalog.by_id(id).expect("model");
                let binding = model.binding_preferring(None).expect("binding");
                let estimate = binding.price.input_cost_micros(policy.estimated_input_tokens)
                    + binding.price.output_cost_micros(policy.estimated_output_tokens);
                prop_assert!(
                    estimate <= budget.as_i64(),
                    "model {id} estimate {estimate} > budget {}",
                    budget.as_i64()
                );
            }
        }
    }

    /// Escalation floor is respected for every kept model (Unknown floor = open).
    #[test]
    fn cost_gate_respects_escalation_floor(policy in policy_strategy()) {
        let catalog = StaticCatalog;
        let candidates = filter_candidates(&catalog, &FilterRequest::default());
        let mut turn = TurnRequest::new(Request {
            candidates: candidates.clone(),
            ..Request::default()
        });
        turn.cost = policy.clone();
        let out = apply_cost_gate(&catalog, &turn, &candidates);
        if policy.escalation_floor != Tier::Unknown {
            for id in &out.candidates.models {
                let model = catalog.by_id(id).expect("model");
                prop_assert!(
                    tier_rank(model.tier) >= tier_rank(policy.escalation_floor),
                    "model {} tier {:?} below floor {:?}",
                    id,
                    model.tier,
                    policy.escalation_floor
                );
            }
        }
    }

    /// FailoverPolicy::new never allows a zero attempt budget.
    #[test]
    fn failover_max_attempts_at_least_one(raw in 0usize..32) {
        let policy = FailoverPolicy::new(raw);
        prop_assert!(policy.max_attempts >= 1);
    }

    /// Status classification is total and deterministic (model-based oracle).
    #[test]
    fn failover_status_classification(status in any::<u16>()) {
        let policy = FailoverPolicy::default();
        let a = policy.classify_status(status);
        let b = policy.classify_status(status);
        prop_assert_eq!(a, b);
        let expected = match status {
            429 | 408 | 500..=599 => FailoverClass::Retryable,
            _ => FailoverClass::NonRetryable,
        };
        prop_assert_eq!(a, expected);
    }

    /// Model-based sequence: retryable failures consume attempts without exceeding max.
    #[test]
    fn failover_attempt_budget_sequence(
        max_attempts in 1usize..8,
        statuses in prop::collection::vec(any::<u16>(), 1..16),
    ) {
        let policy = FailoverPolicy::new(max_attempts);
        let mut attempts = 0usize;
        let mut stopped = false;
        for status in statuses {
            if stopped {
                break;
            }
            attempts += 1;
            prop_assert!(attempts <= policy.max_attempts);
            let class = policy.classify_status(status);
            let err = AttemptError::from_status(status, "fuzz");
            prop_assert_eq!(policy.classify_error(&err), class);
            if class == FailoverClass::NonRetryable || attempts >= policy.max_attempts {
                stopped = true;
            }
        }
        prop_assert!(attempts <= policy.max_attempts);
    }
}

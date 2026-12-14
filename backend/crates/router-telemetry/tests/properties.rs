//! Property tests for session cost aggregation invariants.
//!
//! Raise case count with `PROPTEST_CASES` (default 256).

use chrono::Utc;
use proptest::prelude::*;
use router_telemetry::{
    cost_micros_to_usd, format_cost_usd_str, SessionCostSummary, TelemetryRecord,
};
use uuid::Uuid;

#[derive(Debug, Clone)]
enum CostOp {
    Add {
        provider: String,
        model: String,
        cost_micros: i64,
        input_tokens: i32,
        output_tokens: i32,
    },
}

fn cost_op_strategy() -> impl Strategy<Value = CostOp> {
    (
        "[a-z]{1,12}",
        "[a-z0-9._-]{1,24}",
        -1_000i64..5_000_000,
        -10i32..100_000,
        -10i32..100_000,
    )
        .prop_map(
            |(provider, model, cost_micros, input_tokens, output_tokens)| CostOp::Add {
                provider,
                model,
                cost_micros,
                input_tokens,
                output_tokens,
            },
        )
}

fn record_from_op(session_id: &str, op: &CostOp) -> TelemetryRecord {
    let CostOp::Add {
        provider,
        model,
        cost_micros,
        input_tokens,
        output_tokens,
    } = op;
    TelemetryRecord {
        installation_id: Uuid::nil(),
        api_key_id: None,
        session_id: session_id.to_string(),
        provider: provider.clone(),
        model: model.clone(),
        strategy: "stub".into(),
        route_latency_ms: None,
        upstream_latency_ms: None,
        ttft_ms: None,
        input_tokens: *input_tokens,
        output_tokens: *output_tokens,
        cost_micros: *cost_micros,
        status_code: Some(200),
        error_code: None,
        created_at: Utc::now(),
        request_id: Uuid::new_v4().to_string(),
        span_type: "request".into(),
        trace_id: Uuid::new_v4().to_string(),
        ordinal_tail_shadow: None,
    }
}

proptest! {
    /// Model-based sequence: aggregate cost equals saturating sum of record micros.
    #[test]
    fn session_cost_saturating_sum(ops in prop::collection::vec(cost_op_strategy(), 0..24)) {
        let session = "sess-prop";
        let records: Vec<_> = ops.iter().map(|op| record_from_op(session, op)).collect();
        let summary = SessionCostSummary::from_records(session, &records);

        let mut expected: i64 = 0;
        for op in &ops {
            let CostOp::Add { cost_micros, .. } = op;
            expected = expected.saturating_add(*cost_micros);
        }
        prop_assert_eq!(summary.cost_micros, expected);
        prop_assert_eq!(summary.request_count, records.len() as u64);
        prop_assert_eq!(summary.cost_usd, cost_micros_to_usd(expected));
        prop_assert_eq!(summary.cost_usd_str, format_cost_usd_str(expected));

        let mut model_sum: i64 = 0;
        for m in &summary.models {
            model_sum = model_sum.saturating_add(m.cost_micros);
        }
        prop_assert_eq!(model_sum, summary.cost_micros);
    }

    /// format_cost_usd_str always has a 6-digit fractional part.
    #[test]
    fn format_cost_usd_str_shape(micros in any::<i64>()) {
        let s = format_cost_usd_str(micros);
        let body = s.strip_prefix('-').unwrap_or(&s);
        let (whole, frac) = body.split_once('.').expect("decimal point");
        prop_assert!(!whole.is_empty());
        prop_assert_eq!(frac.len(), 6);
        prop_assert!(frac.chars().all(|c| c.is_ascii_digit()));
        prop_assert!(whole.chars().all(|c| c.is_ascii_digit()));
    }

    /// Empty summary is the identity for an empty op sequence.
    #[test]
    fn empty_summary_zero(_unit in Just(())) {
        let empty = SessionCostSummary::empty("x");
        let from = SessionCostSummary::from_records("x", &[]);
        prop_assert_eq!(empty.cost_micros, from.cost_micros);
        prop_assert_eq!(empty.request_count, 0);
        prop_assert_eq!(empty.cost_usd_str, "0.000000");
    }
}

//! Native Responses empty-then-success retry + partial-then-cut commit proof
//! (upstream #3297 / `c412abb32411`, pure Rust — no Docker/Python smoke).
//!
//! - empty uncommitted stream → empty-completion retry → second attempt settles
//! - partial stream with client-visible bytes → failover refused (committed)

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use router_core::Decision;
use router_serving::{
    AttemptError, AttemptFailure, FailoverError, FailoverExecutor, FailoverPlan, FailoverPolicy,
};
use router_translate::EmptyCompletionError;
use serde_json::json;

fn decision(provider: &str, model: &str) -> Decision {
    Decision::new(provider, model, "responses-cut")
}

fn empty_completion_failure() -> AttemptFailure {
    let err = EmptyCompletionError::openai();
    AttemptFailure::new(AttemptError::from_status(err.status, err.body))
}

fn partial_then_cut_failure() -> AttemptFailure {
    // First byte already forwarded (response.created + partial delta).
    AttemptFailure::committed(AttemptError::from_status(
        502,
        json!({
            "error": {
                "message": "upstream stream cut after partial output",
                "type": "upstream_stream_cut",
            }
        })
        .to_string(),
    ))
}

#[tokio::test]
async fn empty_then_success_retries_then_settles() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let exec = FailoverExecutor::new(FailoverPolicy::new(3));
    // Two OpenAI Responses candidates (dedupe is by provider+model).
    let plan = FailoverPlan::new(decision("openai", "gpt-5.4-nano"))
        .with_fallbacks(vec![decision("openai", "gpt-5.4-nano-retry")]);

    let attempts_clone = Arc::clone(&attempts);
    let (value, trace) = exec
        .execute(&plan, move |_decision, _rescue| {
            let attempts = Arc::clone(&attempts_clone);
            async move {
                let n = attempts.fetch_add(1, Ordering::SeqCst) + 1;
                if n == 1 {
                    // First upstream attempt: empty Responses stream (retryable).
                    Err(empty_completion_failure())
                } else {
                    // Second attempt: partial + response.completed settles.
                    Ok("response.completed")
                }
            }
        })
        .await
        .expect("settle after retry");

    assert_eq!(value, "response.completed");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert_eq!(trace.attempt_count(), 2);
    assert!(!trace.attempts[0].ok);
    assert!(trace.attempts[1].ok);
}

#[tokio::test]
async fn partial_then_cut_refuses_failover_after_commit() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let exec = FailoverExecutor::new(FailoverPolicy::new(3));
    let plan = FailoverPlan::new(decision("openai", "gpt-5.4-nano"))
        .with_fallbacks(vec![decision("openai", "gpt-5.4-nano-fallback")]);

    let attempts_clone = Arc::clone(&attempts);
    let err = exec
        .execute(&plan, move |_decision, _rescue| {
            let attempts = Arc::clone(&attempts_clone);
            async move {
                attempts.fetch_add(1, Ordering::SeqCst);
                // Partial bytes already committed → no second upstream attempt.
                Err::<&str, _>(partial_then_cut_failure())
            }
        })
        .await
        .expect_err("committed cut");

    assert!(matches!(err, FailoverError::Committed { .. }));
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        1,
        "partial-then-cut must not retry after first-byte commit"
    );
}

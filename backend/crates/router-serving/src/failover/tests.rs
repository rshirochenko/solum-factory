use super::*;
use router_core::{Decision, StaticCatalog};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

fn decision(provider: &str, model: &str) -> Decision {
    Decision::new(provider, model, "test")
}

#[test]
fn failover_gate_typestate_blocks_after_commit() {
    let pre = FailoverGate::<PreCommit>::new();
    assert!(pre.may_failover());
    let committed = pre.commit();
    assert!(!committed.may_failover());
}

#[test]
fn classifies_retryable_and_non_retryable_statuses() {
    let policy = FailoverPolicy::default();
    assert!(policy.is_retryable_status(429));
    assert!(policy.is_retryable_status(408));
    assert!(policy.is_retryable_status(503));
    assert!(policy.is_retryable_status(529));
    assert!(policy.is_retryable_status(500));
    assert!(!policy.is_retryable_status(400));
    assert!(!policy.is_retryable_status(401));
    assert!(!policy.is_retryable_status(402));
    assert!(!policy.is_retryable_status(403));
    assert!(!policy.is_retryable_status(404));
    assert!(!policy.is_retryable_status(418));
    assert_eq!(policy.classify_status(400), FailoverClass::NonRetryable);
    assert_eq!(policy.classify_status(429), FailoverClass::Retryable);
}

#[test]
fn classifies_timeout_and_network_as_retryable() {
    let policy = FailoverPolicy::default();
    assert!(policy.is_retryable_error(&AttemptError::Timeout));
    assert!(policy.is_retryable_error(&AttemptError::Network("reset".into())));
    assert!(!policy.is_retryable_error(&AttemptError::from_status(400, "bad")));
    assert!(!policy.is_retryable_error(&AttemptError::Committed));
}

#[test]
fn attempt_error_status_mapping() {
    assert_eq!(AttemptError::from_status(503, "down").status(), Some(503));
    assert_eq!(AttemptError::Timeout.status(), Some(504));
    assert_eq!(AttemptError::Committed.status(), None);
    assert_eq!(AttemptError::Network("x".into()).status(), None);
    assert_eq!(AttemptError::Other("x".into()).status(), None);
}

#[tokio::test]
async fn primary_success_records_one_attempt() {
    let exec = FailoverExecutor::default();
    let plan = FailoverPlan::new(decision("openai", "gpt-4.1-mini"));
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();

    let (value, trace) = exec
        .execute(&plan, move |d, rescued| {
            let calls_c = calls_c.clone();
            async move {
                calls_c.fetch_add(1, Ordering::SeqCst);
                assert_eq!(d.model, "gpt-4.1-mini");
                assert!(!rescued);
                Ok::<_, AttemptFailure>("ok")
            }
        })
        .await
        .expect("success");

    assert_eq!(value, "ok");
    assert_eq!(trace.attempt_count(), 1);
    assert!(trace.failed_models.is_empty());
    assert!(!trace.rescued);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn primary_429_fails_over_to_secondary_provider() {
    let exec = FailoverExecutor::default();
    let plan = FailoverPlan::new(decision("anthropic", "claude-haiku-4-5"))
        .with_fallbacks(vec![decision("openai", "gpt-4.1-mini")]);
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();

    let (value, trace) = exec
        .execute(&plan, move |d, _| {
            let calls_c = calls_c.clone();
            async move {
                let n = calls_c.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    assert_eq!(d.provider, "anthropic");
                    Err(AttemptFailure::new(AttemptError::from_status(
                        429,
                        "rate limited",
                    )))
                } else {
                    assert_eq!(d.provider, "openai");
                    Ok("secondary")
                }
            }
        })
        .await
        .expect("failover success");

    assert_eq!(value, "secondary");
    assert_eq!(trace.attempt_count(), 2);
    assert_eq!(trace.failed_models, vec!["claude-haiku-4-5".to_string()]);
    assert!(!trace.rescued);
    assert_eq!(trace.decision.model, "gpt-4.1-mini");
}

#[tokio::test]
async fn primary_503_fails_over_to_rescue_model() {
    let exec = FailoverExecutor::default();
    let plan = FailoverPlan::new(decision("anthropic", "claude-haiku-4-5"))
        .with_rescue(Some(decision("openai", "gpt-4.1-nano")));
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();

    let (value, trace) = exec
        .execute(&plan, move |d, rescued| {
            let calls_c = calls_c.clone();
            async move {
                let n = calls_c.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    assert!(!rescued);
                    Err(AttemptFailure::new(AttemptError::from_status(
                        503,
                        "unavailable",
                    )))
                } else {
                    assert!(rescued);
                    assert_eq!(d.model, "gpt-4.1-nano");
                    Ok("rescued")
                }
            }
        })
        .await
        .expect("rescue success");

    assert_eq!(value, "rescued");
    assert!(trace.rescued);
    assert_eq!(trace.attempt_count(), 2);
    assert_eq!(trace.decision.model, "gpt-4.1-nano");
}

#[tokio::test]
async fn non_retryable_400_stops_immediately() {
    let exec = FailoverExecutor::default();
    let plan = FailoverPlan::new(decision("openai", "gpt-4.1-mini"))
        .with_fallbacks(vec![decision("anthropic", "claude-haiku-4-5")]);
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();

    let err = exec
        .execute(&plan, move |_, _| {
            let calls_c = calls_c.clone();
            async move {
                calls_c.fetch_add(1, Ordering::SeqCst);
                Err::<&str, _>(AttemptFailure::new(AttemptError::from_status(
                    400,
                    "bad request",
                )))
            }
        })
        .await
        .expect_err("must stop");

    match err {
        FailoverError::NonRetryable {
            error: AttemptError::Status { status: 400, .. },
            attempts: 1,
            ..
        } => {}
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn exhausted_candidates_returns_typed_error() {
    let exec = FailoverExecutor::new(FailoverPolicy::new(2));
    let plan = FailoverPlan::new(decision("anthropic", "claude-haiku-4-5"))
        .with_fallbacks(vec![decision("openai", "gpt-4.1-mini")]);

    let err = exec
        .execute(&plan, move |_, _| async move {
            Err::<(), _>(AttemptFailure::new(AttemptError::from_status(503, "down")))
        })
        .await
        .expect_err("exhausted");

    match &err {
        FailoverError::Exhausted {
            attempts: 2,
            failed_models,
            last_error: AttemptError::Status { status: 503, .. },
        } => {
            assert_eq!(
                failed_models,
                &["claude-haiku-4-5".to_string(), "gpt-4.1-mini".to_string()]
            );
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(err.attempts(), 2);
    assert_eq!(
        err.failed_models(),
        &["claude-haiku-4-5".to_string(), "gpt-4.1-mini".to_string()]
    );
    assert!(matches!(
        err.last_error(),
        Some(AttemptError::Status { status: 503, .. })
    ));
    assert_eq!(FailoverError::EmptyPlan.attempts(), 0);
    assert!(FailoverError::EmptyPlan.failed_models().is_empty());
    assert!(FailoverError::EmptyPlan.last_error().is_none());
}

#[tokio::test]
async fn refuses_failover_after_first_byte_committed() {
    let exec = FailoverExecutor::default();
    let plan = FailoverPlan::new(decision("anthropic", "claude-haiku-4-5"))
        .with_fallbacks(vec![decision("openai", "gpt-4.1-mini")]);

    let err = exec
        .execute(&plan, move |_, _| async move {
            Err::<(), _>(AttemptFailure::committed(AttemptError::from_status(
                503,
                "mid-stream",
            )))
        })
        .await
        .expect_err("committed");

    assert!(matches!(err, FailoverError::Committed { attempts: 1, .. }));
}

#[test]
fn build_plan_prefers_other_provider_fallbacks() {
    let primary = decision("anthropic", "claude-haiku-4-5");
    let candidates = vec![
        "claude-haiku-4-5".into(),
        "claude-sonnet-4-5".into(),
        "gpt-4.1-mini".into(),
    ];
    let plan = build_failover_plan(&StaticCatalog, primary, &candidates, None, None);
    assert_eq!(plan.fallbacks[0].provider, "openai");
    assert_eq!(plan.fallbacks[0].model, "gpt-4.1-mini");
    assert_eq!(plan.fallbacks[1].provider, "anthropic");
    assert_eq!(plan.fallbacks[1].model, "claude-sonnet-4-5");
}

#[test]
fn normalize_max_attempts_never_zero() {
    assert_eq!(normalize_max_attempts(0), 1);
    assert_eq!(normalize_max_attempts(3), 3);
}

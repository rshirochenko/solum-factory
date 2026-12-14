//! Generate NDJSON failover traces for TLC validation (`--features tla-trace`).

#![cfg(feature = "tla-trace")]

use router_core::Decision;
use router_serving::{
    AttemptError, AttemptFailure, FailoverError, FailoverExecutor, FailoverPlan, FailoverPolicy,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

fn decision(provider: &str, model: &str) -> Decision {
    Decision::new(provider, model, "tla-trace")
}

fn trace_path(name: &str) -> std::path::PathBuf {
    let out_dir =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../target/tla-traces");
    std::fs::create_dir_all(&out_dir).ok();
    out_dir.join(name)
}

fn begin_trace(path: &std::path::Path, buggy: bool) {
    std::env::set_var("SOLUM_TLA_TRACE", path);
    if buggy {
        std::env::set_var("SOLUM_TLA_TRACE_BUGGY", "1");
    } else {
        std::env::remove_var("SOLUM_TLA_TRACE_BUGGY");
    }
    router_tla_trace::init_from_env();
}

fn end_trace() {
    std::env::remove_var("SOLUM_TLA_TRACE");
    std::env::remove_var("SOLUM_TLA_TRACE_BUGGY");
}

#[tokio::test]
async fn trace_retryable_then_success() {
    let _guard = router_tla_trace::test_lock();
    let path = trace_path("failover_retry_ok.ndjson");
    begin_trace(&path, false);

    let exec = FailoverExecutor::new(FailoverPolicy::new(3));
    let plan = FailoverPlan::new(decision("anthropic", "claude-haiku-4-5"))
        .with_fallbacks(vec![decision("openai", "gpt-4.1-mini")]);
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();

    let _ = exec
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
                    Ok("ok")
                }
            }
        })
        .await
        .expect("failover ok");

    let text = std::fs::read_to_string(&path).expect("read trace");
    end_trace();
    assert!(text.contains("\"event\":\"Dispatch\""));
    assert!(text.contains("retryable"));
    assert!(text.contains("success"));
    eprintln!("wrote {}", path.display());
}

#[tokio::test]
async fn trace_committed_stops() {
    let _guard = router_tla_trace::test_lock();
    let path = trace_path("failover_committed.ndjson");
    begin_trace(&path, false);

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
    assert!(matches!(err, FailoverError::Committed { .. }));

    let text = std::fs::read_to_string(&path).expect("read");
    end_trace();
    assert!(text.contains("committed_fail"));
    assert!(!text.contains("\"switchedAfterCommit\":true"));
    assert_eq!(text.lines().count(), 1);
    eprintln!("wrote {}", path.display());
}

#[tokio::test]
async fn trace_buggy_continues_after_commit() {
    let _guard = router_tla_trace::test_lock();
    let path = trace_path("failover_buggy_commit.ndjson");
    begin_trace(&path, true);

    let exec = FailoverExecutor::default();
    let plan = FailoverPlan::new(decision("anthropic", "claude-haiku-4-5"))
        .with_fallbacks(vec![decision("openai", "gpt-4.1-mini")]);
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();

    let result = exec
        .execute(&plan, move |_, _| {
            let calls_c = calls_c.clone();
            async move {
                let n = calls_c.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    Err(AttemptFailure::committed(AttemptError::from_status(
                        503,
                        "mid-stream",
                    )))
                } else {
                    Ok("second-attempt")
                }
            }
        })
        .await;

    let text = std::fs::read_to_string(&path).expect("read");
    end_trace();
    assert!(result.is_ok(), "buggy path should reach second attempt");
    assert!(
        text.contains("\"switchedAfterCommit\":true"),
        "buggy trace must show switch after commit:\n{text}"
    );
    assert!(text.lines().count() >= 2);
    eprintln!("wrote buggy {}", path.display());
}

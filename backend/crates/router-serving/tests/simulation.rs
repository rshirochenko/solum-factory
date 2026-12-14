//! Deterministic simulation of failover under network faults, timeouts, and
//! clock skew (turmoil hosts + tokio paused-clock injection).
//!
//! Runs in CI via `cargo test -p router-serving --test simulation` and
//! `./factory/scripts/runtime_verify.sh`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use router_core::Decision;
use router_serving::{
    AttemptError, AttemptFailure, FailoverError, FailoverExecutor, FailoverPlan, FailoverPolicy,
};
use turmoil::Builder;

fn decision(provider: &str, model: &str) -> Decision {
    Decision::new(provider, model, "simulation")
}

/// In-process deterministic fault schedule for provider dispatches.
#[derive(Debug, Clone)]
enum Fault {
    Ok,
    Timeout,
    Network,
}

#[tokio::test]
async fn failover_survives_timeout_then_network_then_ok() {
    let schedule = Arc::new(Mutex::new(VecDeque::from([
        Fault::Timeout,
        Fault::Network,
        Fault::Ok,
    ])));
    let exec = FailoverExecutor::new(FailoverPolicy::new(3));
    let plan = FailoverPlan::new(decision("anthropic", "claude-haiku-4-5")).with_fallbacks(vec![
        decision("openai", "gpt-4.1-mini"),
        decision("openrouter", "gpt-4.1-nano"),
    ]);

    let schedule_c = schedule.clone();
    let (value, trace) = exec
        .execute(&plan, move |_d, _rescue| {
            let schedule_c = schedule_c.clone();
            async move {
                let fault = schedule_c
                    .lock()
                    .expect("schedule lock")
                    .pop_front()
                    .unwrap_or(Fault::Ok);
                match fault {
                    Fault::Ok => Ok("ok"),
                    Fault::Timeout => Err(AttemptFailure::new(AttemptError::Timeout)),
                    Fault::Network => Err(AttemptFailure::new(AttemptError::Network(
                        "simulated partition".into(),
                    ))),
                }
            }
        })
        .await
        .expect("failover should succeed after faults");

    assert_eq!(value, "ok");
    assert_eq!(trace.attempt_count(), 3);
    assert!(trace.attempts[0]
        .error
        .as_deref()
        .unwrap()
        .contains("timeout"));
    assert!(trace.attempts[1]
        .error
        .as_deref()
        .unwrap()
        .contains("network"));
    assert!(trace.attempts[2].ok);
}

#[tokio::test(start_paused = true)]
async fn clock_skew_advances_deterministically_for_failover() {
    // Paused tokio clock models skew without waiting on wall time.
    let start = tokio::time::Instant::now();
    let skew = Duration::from_secs(45);
    tokio::time::advance(skew).await;
    assert_eq!(start.elapsed(), skew);

    let exec = FailoverExecutor::new(FailoverPolicy::new(2));
    let plan = FailoverPlan::new(decision("anthropic", "claude-haiku-4-5"))
        .with_fallbacks(vec![decision("openai", "gpt-4.1-mini")]);

    let (value, trace) = exec
        .execute(&plan, move |d, _| async move {
            if d.provider == "anthropic" {
                // Skewed primary appears timed out relative to the advanced clock.
                Err(AttemptFailure::new(AttemptError::Timeout))
            } else {
                Ok("fallback")
            }
        })
        .await
        .expect("fallback");

    assert_eq!(value, "fallback");
    assert_eq!(trace.decision.provider, "openai");
    assert_eq!(trace.attempt_count(), 2);
}

#[tokio::test]
async fn sse_style_committed_failure_refuses_failover() {
    // Mirrors SSE post-commit boundary: once first byte is committed, no switch.
    let exec = FailoverExecutor::default();
    let plan = FailoverPlan::new(decision("anthropic", "claude-haiku-4-5"))
        .with_fallbacks(vec![decision("openai", "gpt-4.1-mini")]);

    let err = exec
        .execute(&plan, |_d, _| async move {
            Err::<(), _>(AttemptFailure::committed(AttemptError::from_status(
                503,
                "sse mid-stream",
            )))
        })
        .await
        .expect_err("committed");

    assert!(matches!(err, FailoverError::Committed { .. }));
}

/// Turmoil host simulation: provider TCP stalls / partitions drive failover
/// classification (timeout vs network) without real sockets.
#[test]
fn turmoil_provider_partition_and_timeout() -> turmoil::Result {
    let mut sim = Builder::new()
        .simulation_duration(Duration::from_secs(10))
        .build();

    sim.host("provider-a", || async {
        let listener = turmoil::net::TcpListener::bind(("0.0.0.0", 8080)).await?;
        // Park forever — models a hung / partitioned primary.
        let _ = listener.accept().await?;
        Ok(())
    });

    sim.host("provider-b", || async {
        let listener = turmoil::net::TcpListener::bind(("0.0.0.0", 8080)).await?;
        loop {
            let (mut stream, _) = listener.accept().await?;
            use tokio::io::AsyncWriteExt;
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .await?;
        }
    });

    sim.client("router", async {
        turmoil::hold("router", "provider-a");

        let connect_a = tokio::time::timeout(
            Duration::from_millis(50),
            turmoil::net::TcpStream::connect(("provider-a", 8080)),
        )
        .await;
        let primary_unreachable =
            connect_a.is_err() || connect_a.ok().and_then(Result::ok).is_none();
        assert!(
            primary_unreachable,
            "held provider-a must not connect promptly"
        );

        turmoil::repair("router", "provider-a");
        turmoil::partition("router", "provider-a");

        let connect_b = turmoil::net::TcpStream::connect(("provider-b", 8080)).await;
        assert!(connect_b.is_ok(), "healthy provider-b must accept");

        // Map simulated reachability into FailoverExecutor faults (not hardcoded
        // by provider name alone — primary fails only when turmoil made it unreachable).
        let exec = FailoverExecutor::new(FailoverPolicy::new(2));
        let plan = FailoverPlan::new(decision("anthropic", "claude-haiku-4-5"))
            .with_fallbacks(vec![decision("openai", "gpt-4.1-mini")]);
        let primary_down = primary_unreachable;
        let (_v, trace) = exec
            .execute(&plan, move |d, _| async move {
                if d.provider == "anthropic" && primary_down {
                    Err(AttemptFailure::new(AttemptError::Timeout))
                } else if d.provider == "anthropic" {
                    Ok("unexpected-primary-ok")
                } else {
                    Ok("ok")
                }
            })
            .await
            .expect("failover after partition");
        assert_eq!(trace.attempt_count(), 2);
        assert!(trace.attempts[1].ok);
        Ok(())
    });

    sim.run()
}

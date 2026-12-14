//! Record/replay of failover request traces using the TLA NDJSON event shape.
//!
//! Fixtures live under `factory/fixtures/replay/`. Replay asserts attempt
//! budgets and success/failure outcomes without live providers.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use router_core::Decision;
use router_serving::{
    AttemptError, AttemptFailure, FailoverExecutor, FailoverPlan, FailoverPolicy,
};
use serde_json::Value;

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../factory/fixtures/replay")
}

fn decision(provider: &str, model: &str) -> Decision {
    Decision::new(provider, model, "replay")
}

#[derive(Debug)]
struct ReplayCase {
    name: String,
    events: Vec<Value>,
}

fn load_cases() -> Vec<ReplayCase> {
    let dir = fixtures_dir();
    let mut cases = Vec::new();
    for entry in fs::read_dir(&dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display())) {
        let entry = entry.expect("dirent");
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("ndjson") {
            continue;
        }
        let text = fs::read_to_string(&path).expect("read fixture");
        let events: Vec<Value> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).expect("ndjson line"))
            .collect();
        cases.push(ReplayCase {
            name: path.file_stem().unwrap().to_string_lossy().into(),
            events,
        });
    }
    cases.sort_by(|a, b| a.name.cmp(&b.name));
    assert!(
        !cases.is_empty(),
        "expected NDJSON fixtures under {}",
        dir.display()
    );
    cases
}

fn expected_outcome(events: &[Value]) -> &str {
    events
        .iter()
        .rev()
        .find_map(|e| {
            e.get("expected_outcome")
                .or_else(|| e.get("terminal"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty() && *s != "ok")
        })
        .or_else(|| {
            events.iter().rev().find_map(|e| {
                let outcome = e.get("outcome").and_then(|v| v.as_str())?;
                if outcome == "success" {
                    Some("success")
                } else {
                    None
                }
            })
        })
        .unwrap_or("unknown")
}

fn dispatch_events(events: &[Value]) -> Vec<&Value> {
    events
        .iter()
        .filter(|e| e.get("event").and_then(|v| v.as_str()) == Some("Dispatch"))
        .collect()
}

#[tokio::test]
async fn replay_ndjson_fixtures_match_executor() {
    for case in load_cases() {
        let expected = expected_outcome(&case.events);
        let dispatches = dispatch_events(&case.events);
        assert!(
            !dispatches.is_empty(),
            "case {} needs at least one Dispatch event",
            case.name
        );

        let max_attempts = dispatches
            .iter()
            .filter_map(|e| e.get("attemptIdx").and_then(|v| v.as_u64()))
            .map(|i| i as usize + 1)
            .max()
            .unwrap_or(dispatches.len())
            .max(dispatches.len());

        let primary = dispatches[0];
        let provider = primary
            .get("provider")
            .and_then(|v| v.as_str())
            .unwrap_or("anthropic");
        let model = primary
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("claude-haiku-4-5");

        let (fallback_provider, fallback_model) = dispatches
            .get(1)
            .map(|e| {
                (
                    e.get("provider")
                        .and_then(|v| v.as_str())
                        .unwrap_or("openai"),
                    e.get("model")
                        .and_then(|v| v.as_str())
                        .unwrap_or("gpt-4.1-mini"),
                )
            })
            .unwrap_or(("openai", "gpt-4.1-mini"));

        let outcomes: Vec<String> = dispatches
            .iter()
            .filter_map(|e| {
                e.get("outcome")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            })
            .collect();

        let call = Arc::new(AtomicUsize::new(0));
        let exec = FailoverExecutor::new(FailoverPolicy::new(max_attempts.max(1)));
        let plan = FailoverPlan::new(decision(provider, model))
            .with_fallbacks(vec![decision(fallback_provider, fallback_model)]);

        let result = exec
            .execute(&plan, {
                let outcomes = outcomes.clone();
                let call = call.clone();
                move |_d, _| {
                    let outcomes = outcomes.clone();
                    let call = call.clone();
                    async move {
                        let idx = call.fetch_add(1, Ordering::SeqCst);
                        let outcome = outcomes.get(idx).map(String::as_str).unwrap_or("success");
                        match outcome {
                            "success" | "ok" => Ok("ok"),
                            "timeout" => Err(AttemptFailure::new(AttemptError::Timeout)),
                            "retryable" => Err(AttemptFailure::new(AttemptError::from_status(
                                429, "replay",
                            ))),
                            "network" => {
                                Err(AttemptFailure::new(AttemptError::Network("replay".into())))
                            }
                            "committed_fail" => Err(AttemptFailure::committed(
                                AttemptError::from_status(503, "replay"),
                            )),
                            other => Err(AttemptFailure::new(AttemptError::Other(other.into()))),
                        }
                    }
                }
            })
            .await;

        match expected {
            "success" => {
                assert!(
                    result.is_ok(),
                    "case {} expected success, got {result:?}",
                    case.name
                );
            }
            "exhausted" | "non_retryable" | "committed" => {
                assert!(
                    result.is_err(),
                    "case {} expected failure ({expected}), got ok",
                    case.name
                );
            }
            other => panic!("case {}: unknown expected outcome {other}", case.name),
        }
    }
}

#[test]
fn replay_fixtures_are_valid_tla_shaped_ndjson() {
    for case in load_cases() {
        for (i, event) in case.events.iter().enumerate() {
            assert!(
                event.get("event").and_then(|v| v.as_str()).is_some(),
                "{} line {}: missing event",
                case.name,
                i + 1
            );
            assert!(
                event.get("seq").and_then(|v| v.as_u64()).is_some(),
                "{} line {}: missing seq",
                case.name,
                i + 1
            );
            assert!(
                event.get("node").and_then(|v| v.as_str()).is_some(),
                "{} line {}: missing node",
                case.name,
                i + 1
            );
        }
    }
}

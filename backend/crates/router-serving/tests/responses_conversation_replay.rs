//! Upstream `responses_conversation_replay_internal_test.go` Solum subset
//! (`weave-os/router@da61f08503d9`).
//!
//! Models conversation-ledger append accounting without the Go proxy stack or
//! billing debit ledger: completed conversation turns with empty output settle
//! on the first attempt; incomplete / rejected / stateless empty trigger retry.

use router_serving::{classify_native_conversation_attempt, NativeConversationAttemptOutcome};
use serde_json::json;

#[derive(Debug, Clone, Copy)]
enum FirstOutcome {
    Empty,
    Healthy,
    Rejected,
    RejectedThenEmpty,
    Incomplete,
}

fn sse_event(status: &str, output_empty: bool, include_status: bool) -> serde_json::Value {
    let mut response = json!({
        "id": "resp_1",
        "output": if output_empty {
            json!([])
        } else {
            json!([{
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "ok"}]
            }])
        },
        "usage": {"input_tokens": 3, "output_tokens": 0}
    });
    if include_status {
        response["status"] = json!(status);
    }
    json!({
        "type": format!("response.{status}"),
        "response": response
    })
}

fn buffered_body(status: &str, output_empty: bool) -> Vec<u8> {
    let output = if output_empty {
        "[]"
    } else {
        r#"[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"ok"}]}]"#
    };
    format!(
        r#"{{"id":"resp_1","object":"response","status":"{status}","output":{output},"usage":{{"input_tokens":3,"output_tokens":0}}}}"#
    )
    .into_bytes()
}

/// Simulate the proxy retry loop for one conversation case.
fn simulate(
    conversation: bool,
    first: FirstOutcome,
    stream: bool,
) -> (usize /*calls*/, usize /*appends*/) {
    let mut calls = 0;
    let mut appends = 0;
    let max_attempts = 2;
    for attempt in 1..=max_attempts {
        calls += 1;
        let (upstream_err, status, empty, event_status, include_status) = match (attempt, first) {
            (1, FirstOutcome::Rejected | FirstOutcome::RejectedThenEmpty) => {
                (Some(503_u16), "completed", true, "completed", true)
            }
            (1, FirstOutcome::Incomplete) => (None, "incomplete", true, "incomplete", true),
            (1, FirstOutcome::Empty) | (2, FirstOutcome::RejectedThenEmpty) => {
                (None, "completed", true, "completed", true)
            }
            (1, FirstOutcome::Healthy) | (2, _) => (None, "completed", false, "completed", true),
            _ => unreachable!(),
        };

        if let Some(err) = upstream_err {
            // Upstream rejection → retry without append.
            let _ = err;
            continue;
        }

        let body = buffered_body(status, empty);
        let event = sse_event(event_status, empty, include_status);
        let outcome = classify_native_conversation_attempt(
            &body,
            200,
            None,
            conversation,
            stream,
            if stream { Some(&event) } else { None },
        );
        match outcome {
            NativeConversationAttemptOutcome::Settle => {
                if conversation {
                    appends += 1;
                }
                return (calls, appends);
            }
            NativeConversationAttemptOutcome::RetryEmpty => {
                if attempt == max_attempts {
                    // Final attempt still empty: upstream test always ends with a
                    // completed healthy body after retry for incomplete/stateless.
                    // Model the second healthy response when we still have budget.
                    break;
                }
            }
        }
    }
    // After empty reject, the next healthy attempt settles.
    calls += 1;
    let body = buffered_body("completed", false);
    let event = sse_event("completed", false, true);
    let outcome = classify_native_conversation_attempt(
        &body,
        200,
        None,
        conversation,
        stream,
        if stream { Some(&event) } else { None },
    );
    assert_eq!(outcome, NativeConversationAttemptOutcome::Settle);
    if conversation {
        appends += 1;
    }
    (calls, appends)
}

#[test]
fn conversation_completion_replay_matrix() {
    for stream in [false, true] {
        for (name, conversation, first, want_calls, want_appends) in [
            ("completed_string", true, FirstOutcome::Empty, 1, 1),
            ("completed_object", true, FirstOutcome::Empty, 1, 1),
            ("healthy", true, FirstOutcome::Healthy, 1, 1),
            ("explicit_rejection", true, FirstOutcome::Rejected, 2, 1),
            (
                "rejection_then_completion",
                true,
                FirstOutcome::RejectedThenEmpty,
                2,
                1,
            ),
            ("incomplete", true, FirstOutcome::Incomplete, 2, 1),
            ("stateless", false, FirstOutcome::Empty, 2, 0),
            ("null", false, FirstOutcome::Empty, 2, 0),
        ] {
            let (calls, appends) = simulate(conversation, first, stream);
            assert_eq!(
                (calls, appends),
                (want_calls, want_appends),
                "stream={stream} case={name}"
            );
        }
    }
}

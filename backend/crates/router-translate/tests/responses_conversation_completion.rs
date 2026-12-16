//! Upstream `responses_conversation_completion_test.go` (@da61f08503d9).
//!
//! Preserve completed conversation turns with empty native output; reject
//! incomplete / contradictory / unconfirmed / upstream-error cases.

use router_translate::{
    validate_buffered_native_completion, validate_native_responses_event, EmptyCompletionError,
    ResponsesWriterState,
};
use serde_json::json;

#[test]
fn conversation_completion_event_without_status() {
    for (name, payload, conversation, preserve) in [
        (
            "conversation",
            json!({"type":"response.completed","response":{"id":"resp_native","output":[]}}),
            true,
            true,
        ),
        (
            "stateless",
            json!({"type":"response.completed","response":{"id":"resp_native","output":[]}}),
            false,
            false,
        ),
        (
            "incomplete",
            json!({"type":"response.incomplete","response":{"id":"resp_native","output":[]}}),
            true,
            false,
        ),
        (
            "contradictory_status",
            json!({"type":"response.completed","response":{"id":"resp_native","status":"incomplete","output":[]}}),
            true,
            false,
        ),
    ] {
        let mut writer = ResponsesWriterState::default();
        if conversation {
            writer.preserve_native_conversation_completion();
        }
        let result = writer.validate_native_event(&payload);
        if preserve {
            assert!(result.is_ok(), "{name}");
            assert!(
                validate_native_responses_event(&payload, false, true).is_ok(),
                "{name}"
            );
        } else {
            let err = result.expect_err(name);
            assert_eq!(err, EmptyCompletionError::openai(), "{name}");
        }
    }
}

#[test]
fn conversation_buffered_completion_status() {
    for (name, payload, err_status, preserve) in [
        (
            "completed",
            br#"{"id":"resp_native","status":"completed","output":[]}"#.as_slice(),
            None,
            true,
        ),
        (
            "unconfirmed",
            br#"{"id":"resp_native","output":[]}"#.as_slice(),
            None,
            false,
        ),
        (
            "upstream_buffered_error",
            br#"{"id":"resp_native","status":"completed","output":[]}"#.as_slice(),
            Some(502_u16),
            false,
        ),
        (
            "upstream_status_error",
            br#"{"id":"resp_native","status":"completed","output":[]}"#.as_slice(),
            Some(400_u16),
            false,
        ),
    ] {
        let mut writer = ResponsesWriterState::default();
        writer.preserve_native_conversation_completion();
        writer.status_code = 200;
        let result = writer.validate_buffered_native(payload, err_status);
        if preserve {
            assert!(result.is_ok(), "{name}");
            assert!(
                validate_buffered_native_completion(payload, 200, err_status, true).is_ok(),
                "{name}"
            );
        } else {
            let err = result.expect_err(name);
            assert_eq!(err, EmptyCompletionError::openai(), "{name}");
        }
    }
}

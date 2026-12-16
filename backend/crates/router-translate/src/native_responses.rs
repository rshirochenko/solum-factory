//! Native OpenAI Responses empty-terminal validation + conversation preserve.
//!
//! Mirrors the Solum-relevant pieces of upstream
//! `internal/translate/empty_completion.go` +
//! `responses_native_stream.go` / `flushBufferedNativeBody` from
//! `weave-os/router@da61f08503d9`:
//!
//! - Detect a Responses `conversation` ref (string or `{id}`).
//! - When preserve is on, a completed conversation turn with empty `output`
//!   must not be treated as `upstream_empty_completion` (avoids retry /
//!   double-append into the conversation ledger).
//! - SSE: `response.completed` with absent or `"completed"` nested status
//!   is confirmation; incomplete / contradictory status still rejects.
//! - Buffered JSON requires an explicit `"completed"` status, success-class
//!   HTTP status, and valid JSON; an upstream HTTP error overrides preserve.

use serde_json::Value;

use crate::empty_completion::EmptyCompletionError;

/// Native Responses lifecycle status values (upstream `nativeResponsesStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeResponsesStatus {
    Completed,
    Incomplete,
    Queued,
    InProgress,
    Failed,
    Cancelled,
    Other,
}

impl NativeResponsesStatus {
    /// Parse a status string (unknown / empty → [`Other`] / empty handled by caller).
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "completed" => Self::Completed,
            "incomplete" => Self::Incomplete,
            "queued" => Self::Queued,
            "in_progress" => Self::InProgress,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            _ => Self::Other,
        }
    }
}

/// Responses SSE event type relevant to empty-terminal checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponsesEventType {
    Completed,
    Incomplete,
    Failed,
    Other,
}

impl ResponsesEventType {
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "response.completed" => Self::Completed,
            "response.incomplete" => Self::Incomplete,
            "response.failed" => Self::Failed,
            _ => Self::Other,
        }
    }
}

/// True when the Responses request body carries a conversation ref.
///
/// Matches upstream `gjson` check: non-empty string `conversation`, or object
/// with non-empty `conversation.id`. `null` / missing / empty → false.
#[must_use]
pub fn responses_body_has_conversation_ref(body: &Value) -> bool {
    match body.get("conversation") {
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Object(map)) => map
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty()),
        _ => false,
    }
}

/// Byte-slice convenience for [`responses_body_has_conversation_ref`].
#[must_use]
pub fn responses_bytes_have_conversation_ref(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body)
        .ok()
        .is_some_and(|v| responses_body_has_conversation_ref(&v))
}

/// True when a native Responses object is an answer-terminal with no usable output.
#[must_use]
pub fn native_responses_is_empty_terminal(resp: &Value) -> bool {
    let Some(output) = resp.get("output") else {
        return false;
    };
    if !output.is_array() {
        return false;
    }
    let status = resp.get("status").and_then(Value::as_str).unwrap_or("");
    if !native_responses_status_is_answer_terminal(status) {
        return false;
    }
    !native_responses_has_usable_output(resp)
}

fn native_responses_status_is_answer_terminal(status: &str) -> bool {
    match NativeResponsesStatus::parse(status) {
        NativeResponsesStatus::Completed | NativeResponsesStatus::Incomplete => true,
        NativeResponsesStatus::Other if status.is_empty() => true,
        _ => false,
    }
}

/// True when a native Responses object has usable assistant output.
#[must_use]
pub fn native_responses_has_usable_output(resp: &Value) -> bool {
    let Some(Value::Array(items)) = resp.get("output") else {
        return false;
    };
    items.iter().any(native_responses_item_has_usable_output)
}

fn native_responses_item_has_usable_output(item: &Value) -> bool {
    let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
    match item_type {
        "message" => {
            let Some(Value::Array(parts)) = item.get("content") else {
                return false;
            };
            parts.iter().any(native_responses_content_has_usable_output)
        }
        "function_call" => item
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|n| !n.is_empty()),
        "custom_tool_call" => item
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|n| !n.is_empty()),
        "computer_call" => {
            item.get("call_id")
                .and_then(Value::as_str)
                .is_some_and(|id| !id.is_empty())
                || item.get("action").is_some()
        }
        "reasoning" => reasoning_summary_nonempty(item.get("summary")),
        _ => false,
    }
}

fn native_responses_content_has_usable_output(part: &Value) -> bool {
    match part.get("type").and_then(Value::as_str).unwrap_or("") {
        "output_text" => part
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|t| !t.is_empty()),
        "refusal" => part
            .get("refusal")
            .and_then(Value::as_str)
            .is_some_and(|t| !t.is_empty()),
        _ => false,
    }
}

fn reasoning_summary_nonempty(summary: Option<&Value>) -> bool {
    match summary {
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(parts)) => parts.iter().any(|part| {
            part.get("text")
                .and_then(Value::as_str)
                .is_some_and(|t| !t.is_empty())
        }),
        _ => false,
    }
}

/// Validate a native Responses SSE event for empty-terminal rejection.
///
/// When `preserve_conversation_completion` is set and the event is
/// `response.completed` with absent or `"completed"` nested status, empty
/// output is allowed (upstream `validateNativeResponsesEvent`).
pub fn validate_native_responses_event(
    event: &Value,
    has_upstream_output: bool,
    preserve_conversation_completion: bool,
) -> Result<(), EmptyCompletionError> {
    let event_type =
        ResponsesEventType::parse(event.get("type").and_then(Value::as_str).unwrap_or(""));
    match event_type {
        ResponsesEventType::Completed | ResponsesEventType::Incomplete => {
            let resp = event.get("response").unwrap_or(&Value::Null);
            let status_value = resp.get("status");
            let status_str = status_value.and_then(Value::as_str);
            if preserve_conversation_completion
                && event_type == ResponsesEventType::Completed
                && (status_value.is_none()
                    || status_str.is_some_and(|s| {
                        NativeResponsesStatus::parse(s) == NativeResponsesStatus::Completed
                    }))
            {
                return Ok(());
            }
            if !has_upstream_output && native_responses_is_empty_terminal(resp) {
                return Err(EmptyCompletionError::openai());
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Effective HTTP status for buffered native flush (WriteHeader + upstream err).
///
/// Mirrors upstream `flushBufferedNativeBody` status resolution: default 200,
/// then replace with upstream error status (≥400) when the recorded status is
/// still below 400.
#[must_use]
pub fn effective_native_http_status(
    recorded_status: u16,
    upstream_error_status: Option<u16>,
) -> u16 {
    let mut status = if recorded_status == 0 {
        200
    } else {
        recorded_status
    };
    if status < 400 {
        if let Some(err_status) = upstream_error_status {
            if err_status >= 400 {
                status = err_status;
            }
        }
    }
    status
}

/// Validate a buffered native Responses JSON body before flush / settlement.
///
/// Empty terminals are rejected unless preserve is on, status is explicitly
/// `"completed"`, HTTP status is success-class (2xx), and the body is valid JSON.
pub fn validate_buffered_native_completion(
    body: &[u8],
    recorded_status: u16,
    upstream_error_status: Option<u16>,
    preserve_conversation_completion: bool,
) -> Result<(), EmptyCompletionError> {
    let status = effective_native_http_status(recorded_status, upstream_error_status);
    let Ok(root) = serde_json::from_slice::<Value>(body) else {
        // Invalid JSON: empty-terminal check does not apply (upstream still
        // may write bytes; Solum settlement gate only rejects empty terminals).
        return Ok(());
    };
    if !native_responses_is_empty_terminal(&root) {
        return Ok(());
    }
    let ok_status = (200..300).contains(&status);
    let completed = root
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|s| NativeResponsesStatus::parse(s) == NativeResponsesStatus::Completed);
    if !preserve_conversation_completion || !completed || !ok_status {
        return Err(EmptyCompletionError::openai());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn conversation_ref_string_and_object() {
        assert!(responses_body_has_conversation_ref(&json!({
            "conversation": "conv_fixture"
        })));
        assert!(responses_body_has_conversation_ref(&json!({
            "conversation": {"id": "conv_fixture"}
        })));
        assert!(!responses_body_has_conversation_ref(&json!({
            "conversation": null
        })));
        assert!(!responses_body_has_conversation_ref(&json!({
            "conversation": ""
        })));
        assert!(!responses_body_has_conversation_ref(&json!({
            "conversation": {"id": ""}
        })));
        assert!(!responses_body_has_conversation_ref(&json!({})));
    }

    #[test]
    fn empty_completed_is_empty_terminal() {
        let resp = json!({"id":"resp","status":"completed","output":[]});
        assert!(native_responses_is_empty_terminal(&resp));
    }

    #[test]
    fn queued_background_is_not_empty_terminal() {
        let resp = json!({"id":"resp","status":"queued","output":[]});
        assert!(!native_responses_is_empty_terminal(&resp));
    }

    #[test]
    fn message_text_is_usable() {
        let resp = json!({
            "status": "completed",
            "output": [{
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "ok"}]
            }]
        });
        assert!(native_responses_has_usable_output(&resp));
        assert!(!native_responses_is_empty_terminal(&resp));
    }

    #[test]
    fn sse_completed_without_status_preserved() {
        let event = json!({
            "type": "response.completed",
            "response": {"id": "resp_native", "output": []}
        });
        assert!(validate_native_responses_event(&event, false, true).is_ok());
        assert!(validate_native_responses_event(&event, false, false)
            .unwrap_err()
            .is_upstream_empty_completion());
    }

    #[test]
    fn sse_incomplete_rejects_even_with_preserve() {
        let event = json!({
            "type": "response.incomplete",
            "response": {"id": "resp_native", "output": []}
        });
        assert!(validate_native_responses_event(&event, false, true)
            .unwrap_err()
            .is_upstream_empty_completion());
    }

    #[test]
    fn sse_contradictory_status_rejects() {
        let event = json!({
            "type": "response.completed",
            "response": {"id": "resp_native", "status": "incomplete", "output": []}
        });
        assert!(validate_native_responses_event(&event, false, true)
            .unwrap_err()
            .is_upstream_empty_completion());
    }

    #[test]
    fn buffered_completed_preserved() {
        let body = br#"{"id":"resp_native","status":"completed","output":[]}"#;
        assert!(validate_buffered_native_completion(body, 200, None, true).is_ok());
    }

    #[test]
    fn buffered_unconfirmed_status_rejects() {
        let body = br#"{"id":"resp_native","output":[]}"#;
        assert!(validate_buffered_native_completion(body, 200, None, true)
            .unwrap_err()
            .is_upstream_empty_completion());
    }

    #[test]
    fn buffered_upstream_error_overrides_preserve() {
        let body = br#"{"id":"resp_native","status":"completed","output":[]}"#;
        assert!(
            validate_buffered_native_completion(body, 200, Some(502), true)
                .unwrap_err()
                .is_upstream_empty_completion()
        );
        assert!(
            validate_buffered_native_completion(body, 200, Some(400), true)
                .unwrap_err()
                .is_upstream_empty_completion()
        );
    }

    #[test]
    fn effective_status_defaults_and_overrides() {
        assert_eq!(effective_native_http_status(0, None), 200);
        assert_eq!(effective_native_http_status(201, None), 201);
        assert_eq!(effective_native_http_status(200, Some(502)), 502);
        assert_eq!(effective_native_http_status(400, Some(502)), 400);
    }
}

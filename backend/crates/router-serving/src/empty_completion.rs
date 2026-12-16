//! Reject empty buffered Responses completions before settlement.
//!
//! Mirrors the upstream `dispatchChatTurn` hook that calls
//! `ResponsesWriter.ValidateBufferedTranslatedCompletion` after a successful
//! Responses attempt and before debit / settlement (upstream `85d0be03e074`).
//! Solum has no credit ledger; this gate still prevents empty bodies from
//! being treated as successful Responses turns (and remains failover-retryable).
//!
//! Upstream `da61f08503d9`: native Responses conversation turns that complete
//! with empty `output` must settle (no retry) so conversation ledgers do not
//! double-append input.

use serde_json::Value;

use router_translate::{
    openai_chat_settles_responses, validate_buffered_native_completion,
    validate_buffered_translated_completion, validate_native_responses_event, EmptyCompletionError,
    OpenAiChatResponse,
};

use crate::failover::{AttemptError, AttemptFailure};

/// Map an [`EmptyCompletionError`] into a retryable failover failure (HTTP 502).
#[must_use]
pub fn attempt_failure_from_empty_completion(err: EmptyCompletionError) -> AttemptFailure {
    AttemptFailure::new(AttemptError::from_status(err.status, err.body))
}

/// Validate a buffered translated Chat Completions body before Responses settlement.
///
/// Skips when `passthrough`, `streaming`, `status_code >= 400`, or the body is
/// not valid JSON — matching upstream `ValidateBufferedTranslatedCompletion`.
pub fn validate_responses_settlement_buffered(
    body: &[u8],
    status_code: u16,
    streaming: bool,
    passthrough: bool,
) -> Result<(), AttemptFailure> {
    validate_buffered_translated_completion(body, status_code, streaming, passthrough)
        .map_err(attempt_failure_from_empty_completion)
}

/// Validate a buffered native Responses body before settlement.
///
/// When `preserve_conversation_completion` is set, an explicitly `"completed"`
/// empty terminal with a success-class HTTP status settles without retry.
pub fn validate_native_responses_settlement_buffered(
    body: &[u8],
    status_code: u16,
    upstream_error_status: Option<u16>,
    preserve_conversation_completion: bool,
) -> Result<(), AttemptFailure> {
    validate_buffered_native_completion(
        body,
        status_code,
        upstream_error_status,
        preserve_conversation_completion,
    )
    .map_err(attempt_failure_from_empty_completion)
}

/// Validate a native Responses SSE terminal event before settlement / commit.
pub fn validate_native_responses_settlement_event(
    event: &Value,
    has_upstream_output: bool,
    preserve_conversation_completion: bool,
) -> Result<(), AttemptFailure> {
    validate_native_responses_event(event, has_upstream_output, preserve_conversation_completion)
        .map_err(attempt_failure_from_empty_completion)
}

/// Reject a typed OpenAI Chat Completions response with no usable assistant output.
///
/// Length-capped turns (`finish_reason == "length"`) settle even without
/// visible text/tool output (upstream #3311). Used by Solum's `/v1/responses`
/// path after upstream decode and before the success body / telemetry settlement.
pub fn reject_empty_openai_chat_completion(
    resp: &OpenAiChatResponse,
) -> Result<(), AttemptFailure> {
    if openai_chat_settles_responses(resp) {
        return Ok(());
    }
    Err(attempt_failure_from_empty_completion(
        EmptyCompletionError::openai(),
    ))
}

/// Decide whether a native Responses attempt should settle or retry.
///
/// Models the Solum-relevant pieces of upstream
/// `TestProxyOpenAIResponses_ConversationCompletionReplay` without the billing
/// ledger: conversation + completed empty → settle; incomplete / no preserve →
/// empty-completion retryable failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeConversationAttemptOutcome {
    /// Treat the attempt as a successful settlement (no failover retry).
    Settle,
    /// Reject as empty completion (failover may retry).
    RetryEmpty,
}

/// Classify a native Responses attempt for conversation-aware settlement.
#[must_use]
pub fn classify_native_conversation_attempt(
    body: &[u8],
    status_code: u16,
    upstream_error_status: Option<u16>,
    preserve_conversation_completion: bool,
    streaming: bool,
    sse_event: Option<&Value>,
) -> NativeConversationAttemptOutcome {
    if let Some(err_status) = upstream_error_status {
        if err_status >= 400 {
            // Explicit upstream rejection is not an empty-completion preserve case;
            // callers should treat this as a normal upstream failure / retry.
            return NativeConversationAttemptOutcome::RetryEmpty;
        }
    }
    let result = if streaming {
        let Some(event) = sse_event else {
            return NativeConversationAttemptOutcome::RetryEmpty;
        };
        validate_native_responses_settlement_event(event, false, preserve_conversation_completion)
    } else {
        validate_native_responses_settlement_buffered(
            body,
            status_code,
            upstream_error_status,
            preserve_conversation_completion,
        )
    };
    match result {
        Ok(()) => NativeConversationAttemptOutcome::Settle,
        Err(_) => NativeConversationAttemptOutcome::RetryEmpty,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_translate::openai::OpenAiToolCallFunction;
    use router_translate::{
        OpenAiChatMessage, OpenAiChoice, OpenAiMessageContent, OpenAiToolCall,
        UPSTREAM_EMPTY_COMPLETION_TYPE,
    };

    fn chat_with_content(content: Option<OpenAiMessageContent>) -> OpenAiChatResponse {
        OpenAiChatResponse {
            id: "chatcmpl_test".into(),
            object: "chat.completion".into(),
            created: None,
            model: "gpt-test".into(),
            choices: vec![OpenAiChoice {
                index: 0,
                message: OpenAiChatMessage {
                    role: "assistant".into(),
                    content,
                    tool_calls: None,
                    tool_call_id: None,
                    name: None,
                    reasoning_content: None,
                },
                finish_reason: Some("stop".into()),
            }],
            usage: None,
        }
    }

    fn assert_empty_completion_failure(err: &AttemptFailure) {
        assert_eq!(err.error.status(), Some(502));
        match &err.error {
            AttemptError::Status { message, .. } => {
                assert!(
                    message.contains(UPSTREAM_EMPTY_COMPLETION_TYPE),
                    "expected empty-completion type in {message}"
                );
            }
            other => panic!("expected Status error, got {other:?}"),
        }
    }

    #[test]
    fn buffered_empty_rejected_before_settlement() {
        let body = br#"{"choices":[{"message":{"content":null},"finish_reason":"stop"}]}"#;
        let err = validate_responses_settlement_buffered(body, 200, false, false)
            .expect_err("empty body");
        assert_empty_completion_failure(&err);
    }

    #[test]
    fn buffered_empty_created_status_still_rejected() {
        let body = br#"{"choices":[{"message":{"content":null},"finish_reason":"stop"}]}"#;
        let err = validate_responses_settlement_buffered(body, 201, false, false)
            .expect_err("created empty");
        assert_empty_completion_failure(&err);
    }

    #[test]
    fn buffered_error_status_skips_empty_gate() {
        let body = br#"{"choices":[{"message":{"content":null},"finish_reason":"stop"}]}"#;
        assert!(validate_responses_settlement_buffered(body, 429, false, false).is_ok());
        assert!(validate_responses_settlement_buffered(body, 500, false, false).is_ok());
    }

    #[test]
    fn buffered_streaming_or_passthrough_skips_gate() {
        let body = br#"{"choices":[{"message":{"content":null},"finish_reason":"stop"}]}"#;
        assert!(validate_responses_settlement_buffered(body, 200, true, false).is_ok());
        assert!(validate_responses_settlement_buffered(body, 200, false, true).is_ok());
    }

    #[test]
    fn buffered_healthy_body_passes() {
        let body = br#"{"choices":[{"message":{"role":"assistant","content":"answer"},"finish_reason":"stop"}]}"#;
        assert!(validate_responses_settlement_buffered(body, 200, false, false).is_ok());
    }

    #[test]
    fn typed_null_content_rejected() {
        let resp = chat_with_content(None);
        let err = reject_empty_openai_chat_completion(&resp).expect_err("null content");
        assert_empty_completion_failure(&err);
    }

    #[test]
    fn typed_length_cap_without_visible_output_settles() {
        let mut resp = chat_with_content(None);
        resp.choices[0].finish_reason = Some("length".into());
        assert!(reject_empty_openai_chat_completion(&resp).is_ok());
    }

    #[test]
    fn buffered_length_cap_settles_before_settlement() {
        let body = br#"{"choices":[{"message":{"content":null,"reasoning_content":"thinking"},"finish_reason":"length"}],"usage":{"prompt_tokens":12,"completion_tokens":7,"total_tokens":19}}"#;
        assert!(validate_responses_settlement_buffered(body, 200, false, false).is_ok());
    }

    #[test]
    fn typed_empty_string_rejected() {
        let resp = chat_with_content(Some(OpenAiMessageContent::Text(String::new())));
        let err = reject_empty_openai_chat_completion(&resp).expect_err("empty string");
        assert_empty_completion_failure(&err);
    }

    #[test]
    fn typed_text_accepted() {
        let resp = chat_with_content(Some(OpenAiMessageContent::Text("answer".into())));
        assert!(reject_empty_openai_chat_completion(&resp).is_ok());
    }

    #[test]
    fn typed_tool_call_accepted() {
        let mut resp = chat_with_content(None);
        resp.choices[0].message.tool_calls = Some(vec![OpenAiToolCall {
            id: "call_1".into(),
            call_type: "function".into(),
            function: OpenAiToolCallFunction {
                name: "lookup".into(),
                arguments: "{}".into(),
            },
            index: None,
        }]);
        assert!(reject_empty_openai_chat_completion(&resp).is_ok());
    }

    #[test]
    fn empty_completion_is_retryable_status() {
        use crate::failover::FailoverPolicy;
        let err = attempt_failure_from_empty_completion(EmptyCompletionError::openai());
        assert!(FailoverPolicy::default().is_retryable_error(&err.error));
        assert_empty_completion_failure(&err);
    }

    #[test]
    fn native_conversation_empty_completed_settles() {
        let body = br#"{"id":"resp_1","status":"completed","output":[]}"#;
        assert_eq!(
            classify_native_conversation_attempt(body, 200, None, true, false, None),
            NativeConversationAttemptOutcome::Settle
        );
        assert!(validate_native_responses_settlement_buffered(body, 200, None, true).is_ok());
    }

    #[test]
    fn native_stateless_empty_retries() {
        let body = br#"{"id":"resp_1","status":"completed","output":[]}"#;
        assert_eq!(
            classify_native_conversation_attempt(body, 200, None, false, false, None),
            NativeConversationAttemptOutcome::RetryEmpty
        );
    }

    #[test]
    fn native_incomplete_retries_with_preserve() {
        let body = br#"{"id":"resp_1","status":"incomplete","output":[]}"#;
        assert_eq!(
            classify_native_conversation_attempt(body, 200, None, true, false, None),
            NativeConversationAttemptOutcome::RetryEmpty
        );
    }

    #[test]
    fn native_sse_completed_without_status_settles_with_preserve() {
        use serde_json::json;
        let event = json!({
            "type": "response.completed",
            "response": {"id": "resp_1", "output": []}
        });
        assert_eq!(
            classify_native_conversation_attempt(b"", 200, None, true, true, Some(&event)),
            NativeConversationAttemptOutcome::Settle
        );
        assert_eq!(
            classify_native_conversation_attempt(b"", 200, None, false, true, Some(&event)),
            NativeConversationAttemptOutcome::RetryEmpty
        );
    }

    #[test]
    fn native_upstream_rejection_does_not_preserve() {
        let body = br#"{"id":"resp_1","status":"completed","output":[]}"#;
        assert_eq!(
            classify_native_conversation_attempt(body, 200, Some(503), true, false, None),
            NativeConversationAttemptOutcome::RetryEmpty
        );
        // Exactly 400 is an upstream rejection boundary (>= 400).
        assert_eq!(
            classify_native_conversation_attempt(body, 200, Some(400), true, false, None),
            NativeConversationAttemptOutcome::RetryEmpty
        );
    }

    #[test]
    fn native_non_error_upstream_status_still_settles_with_preserve() {
        // Only HTTP statuses >= 400 force retry. A non-error upstream status
        // must fall through to buffered validation (kills >=↔< mutants).
        let body = br#"{"id":"resp_1","status":"completed","output":[]}"#;
        assert_eq!(
            classify_native_conversation_attempt(body, 200, Some(399), true, false, None),
            NativeConversationAttemptOutcome::Settle
        );
        assert_eq!(
            classify_native_conversation_attempt(body, 200, Some(200), true, false, None),
            NativeConversationAttemptOutcome::Settle
        );
    }
}

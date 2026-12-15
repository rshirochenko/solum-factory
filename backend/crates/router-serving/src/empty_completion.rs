//! Reject empty buffered Responses completions before settlement.
//!
//! Mirrors the upstream `dispatchChatTurn` hook that calls
//! `ResponsesWriter.ValidateBufferedTranslatedCompletion` after a successful
//! Responses attempt and before debit / settlement (upstream `85d0be03e074`).
//! Solum has no credit ledger; this gate still prevents empty bodies from
//! being treated as successful Responses turns (and remains failover-retryable).

use router_translate::{
    openai_chat_has_usable_output, validate_buffered_translated_completion, EmptyCompletionError,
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

/// Reject a typed OpenAI Chat Completions response with no usable assistant output.
///
/// Used by Solum's `/v1/responses` path after upstream decode and before the
/// success body / telemetry settlement.
pub fn reject_empty_openai_chat_completion(
    resp: &OpenAiChatResponse,
) -> Result<(), AttemptFailure> {
    if openai_chat_has_usable_output(resp) {
        return Ok(());
    }
    Err(attempt_failure_from_empty_completion(
        EmptyCompletionError::openai(),
    ))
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
}

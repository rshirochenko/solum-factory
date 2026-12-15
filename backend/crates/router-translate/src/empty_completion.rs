//! Empty upstream completion detection for Responses translation.
//!
//! Mirrors `internal/translate/empty_completion.go` (upstream `85d0be03e074`):
//! buffered translated Chat Completions must carry usable assistant output
//! (text or named tool call) before Responses settlement. Reasoning-only
//! bodies are treated as empty.

use serde_json::Value;
use thiserror::Error;

use crate::openai::{
    OpenAiChatMessage, OpenAiChatResponse, OpenAiContentPart, OpenAiMessageContent,
};

/// Upstream error `type` for empty completions.
pub const UPSTREAM_EMPTY_COMPLETION_TYPE: &str = "upstream_empty_completion";

/// Human-readable empty-completion message (OpenAI error envelope).
pub const UPSTREAM_EMPTY_COMPLETION_MESSAGE: &str = "Upstream returned no assistant output.";

/// Sentinel cause string matching upstream `ErrUpstreamEmptyCompletion`.
pub const UPSTREAM_EMPTY_COMPLETION_CAUSE: &str = "upstream returned an empty completion";

/// Empty buffered / terminal completion rejected before Responses settlement.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{message}")]
pub struct EmptyCompletionError {
    /// HTTP status to surface to the client (502 Bad Gateway upstream).
    pub status: u16,
    /// OpenAI-shaped error JSON body.
    pub body: String,
    /// Stable message text.
    pub message: String,
}

impl EmptyCompletionError {
    /// Build the OpenAI error envelope used by ResponsesWriter Finalize / validate.
    #[must_use]
    pub fn openai() -> Self {
        let body = openai_error_body(
            UPSTREAM_EMPTY_COMPLETION_TYPE,
            UPSTREAM_EMPTY_COMPLETION_MESSAGE,
        );
        Self {
            status: 502,
            body,
            message: UPSTREAM_EMPTY_COMPLETION_MESSAGE.to_string(),
        }
    }

    /// True when this error unwraps to the empty-completion sentinel.
    #[must_use]
    pub fn is_upstream_empty_completion(&self) -> bool {
        self.message == UPSTREAM_EMPTY_COMPLETION_MESSAGE
            || self.body.contains(UPSTREAM_EMPTY_COMPLETION_TYPE)
    }
}

/// Buffered translated Chat Completions body awaiting Responses settlement.
///
/// Solum MVP stand-in for upstream `ResponsesWriter` buffer fields used by
/// [`ValidateBufferedTranslatedCompletion`](BufferedTranslatedCompletion::validate).
#[derive(Debug, Clone, Default)]
pub struct BufferedTranslatedCompletion {
    body: Vec<u8>,
    status_code: u16,
    passthrough: bool,
    streaming: bool,
}

impl BufferedTranslatedCompletion {
    /// Start a buffered non-streaming translated completion recorder.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record the upstream HTTP status (0 means WriteHeader was never called).
    pub fn set_status_code(&mut self, status_code: u16) {
        self.status_code = status_code;
    }

    /// Mark native / passthrough Responses (skip translated-chat validation).
    pub fn set_passthrough(&mut self, passthrough: bool) {
        self.passthrough = passthrough;
    }

    /// Mark streaming mode (skip buffered non-stream validation).
    pub fn set_streaming(&mut self, streaming: bool) {
        self.streaming = streaming;
    }

    /// Replace the buffered upstream (translated chat) body bytes.
    pub fn set_body(&mut self, body: impl Into<Vec<u8>>) {
        self.body = body.into();
    }

    /// Append bytes to the buffer (Write analogue).
    pub fn write_all(&mut self, data: &[u8]) {
        self.body.extend_from_slice(data);
    }

    /// Current HTTP status code.
    #[must_use]
    pub fn status_code(&self) -> u16 {
        self.status_code
    }

    /// Buffered body bytes.
    #[must_use]
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// Mirrors upstream `ResponsesWriter.ValidateBufferedTranslatedCompletion`.
    ///
    /// Returns `Ok(())` when validation is skipped (passthrough, streaming,
    /// HTTP ≥ 400, or invalid JSON) or when the body has usable output.
    /// Returns [`EmptyCompletionError`] when a success-class buffered body has
    /// no assistant text and no named tool call.
    pub fn validate(&self) -> Result<(), EmptyCompletionError> {
        validate_buffered_translated_completion(
            &self.body,
            self.status_code,
            self.streaming,
            self.passthrough,
        )
    }
}

/// Free-function form of upstream `ValidateBufferedTranslatedCompletion`.
pub fn validate_buffered_translated_completion(
    body: &[u8],
    status_code: u16,
    streaming: bool,
    passthrough: bool,
) -> Result<(), EmptyCompletionError> {
    if passthrough || streaming || status_code >= 400 || !json_valid(body) {
        return Ok(());
    }
    if !chat_completion_has_usable_output(body) {
        return Err(EmptyCompletionError::openai());
    }
    Ok(())
}

/// True when a Chat Completions JSON body has usable assistant output.
#[must_use]
pub fn chat_completion_has_usable_output(body: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    let Some(choice) = value.pointer("/choices/0/message") else {
        return serde_json::from_slice::<OpenAiChatResponse>(body)
            .ok()
            .is_some_and(|r| openai_chat_has_usable_output(&r));
    };
    if chat_content_has_text(choice.get("content")) {
        return true;
    }
    if let Some(Value::Array(tool_calls)) = choice.get("tool_calls") {
        for tool_call in tool_calls {
            let name = tool_call
                .pointer("/function/name")
                .and_then(Value::as_str)
                .unwrap_or("");
            if !name.is_empty() {
                return true;
            }
        }
    }
    false
}

/// Typed OpenAI Chat Completions usable-output check (Solum Responses path).
#[must_use]
pub fn openai_chat_has_usable_output(resp: &OpenAiChatResponse) -> bool {
    let Some(choice) = resp.choices.first() else {
        return false;
    };
    message_has_usable_output(&choice.message)
}

fn message_has_usable_output(message: &OpenAiChatMessage) -> bool {
    if chat_message_content_has_text(message.content.as_ref()) {
        return true;
    }
    if let Some(tool_calls) = message.tool_calls.as_ref() {
        for call in tool_calls {
            if !call.function.name.is_empty() {
                return true;
            }
        }
    }
    false
}

fn chat_message_content_has_text(content: Option<&OpenAiMessageContent>) -> bool {
    match content {
        Some(OpenAiMessageContent::Text(text)) => !text.is_empty(),
        Some(OpenAiMessageContent::Parts(parts)) => parts.iter().any(|part| match part {
            OpenAiContentPart::Text { text } => !text.is_empty(),
            OpenAiContentPart::ImageUrl { .. } => false,
        }),
        None => false,
    }
}

fn chat_content_has_text(content: Option<&Value>) -> bool {
    !chat_content_text(content).is_empty()
}

fn chat_content_text(content: Option<&Value>) -> String {
    let Some(content) = content else {
        return String::new();
    };
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => {
            let mut text = String::new();
            for part in parts {
                if let Some(chunk) = part.get("text").and_then(Value::as_str) {
                    if !chunk.is_empty() {
                        text.push_str(chunk);
                    }
                }
            }
            text
        }
        _ => String::new(),
    }
}

fn json_valid(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body).is_ok()
}

fn openai_error_body(err_type: &str, msg: &str) -> String {
    let err_type = if err_type.is_empty() {
        "api_error"
    } else {
        err_type
    };
    let msg = if msg.is_empty() {
        "upstream Responses request failed"
    } else {
        msg
    };
    serde_json::json!({
        "error": {
            "message": msg,
            "type": err_type,
        }
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_content_is_not_usable() {
        let body = br#"{"choices":[{"message":{"content":null},"finish_reason":"stop"}]}"#;
        assert!(!chat_completion_has_usable_output(body));
    }

    #[test]
    fn array_text_content_is_usable() {
        let body = br#"{"choices":[{"message":{"role":"assistant","content":[{"type":"text","text":"ok"}]},"finish_reason":"stop"}]}"#;
        assert!(chat_completion_has_usable_output(body));
    }

    #[test]
    fn named_tool_call_is_usable() {
        let body = br#"{"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"lookup","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}"#;
        assert!(chat_completion_has_usable_output(body));
    }

    #[test]
    fn reasoning_only_is_not_usable() {
        let body = br#"{"choices":[{"message":{"role":"assistant","reasoning_content":"internal"},"finish_reason":"stop"}]}"#;
        assert!(!chat_completion_has_usable_output(body));
    }

    #[test]
    fn buffered_empty_validation_matches_status_matrix() {
        for status in [0_u16, 200, 201, 302, 429] {
            let mut buf = BufferedTranslatedCompletion::new();
            buf.set_status_code(status);
            buf.set_body(
                br#"{"choices":[{"message":{"content":null},"finish_reason":"stop"}]}"#.to_vec(),
            );
            let precheck = buf.validate();
            if status >= 400 {
                assert!(
                    precheck.is_ok(),
                    "status {status} should skip empty validation"
                );
            } else {
                let err = precheck.expect_err("empty success-class body");
                assert!(err.is_upstream_empty_completion());
                assert_eq!(err.status, 502);
                assert!(err.body.contains(UPSTREAM_EMPTY_COMPLETION_TYPE));
            }
        }
    }

    #[test]
    fn streaming_or_passthrough_skips_validation() {
        let empty = br#"{"choices":[{"message":{"content":null},"finish_reason":"stop"}]}"#;
        assert!(validate_buffered_translated_completion(empty, 200, true, false).is_ok());
        assert!(validate_buffered_translated_completion(empty, 200, false, true).is_ok());
        assert!(validate_buffered_translated_completion(b"not-json", 200, false, false).is_ok());
    }
}

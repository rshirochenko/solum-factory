//! Empty upstream completion detection for Responses translation.
//!
//! Mirrors `internal/translate/empty_completion.go` (upstream `85d0be03e074`)
//! and the shared buffered classification cache from upstream `2da9e18bb5c6`
//! (#3295): one parse/empty classification is shared across settlement validate
//! and finalize rendering. Reasoning-only bodies are treated as empty.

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

/// Chat Completions `finish_reason` for a max-tokens / length cap.
pub const CHAT_FINISH_LENGTH: &str = "length";

/// Chat Completions `finish_reason` for provider content moderation.
pub const CHAT_FINISH_FILTERED: &str = "content_filter";

/// Responses terminal event type for a settled completion.
pub const RESPONSES_EVENT_COMPLETED: &str = "response.completed";

/// Responses terminal event type for incomplete output (cap / filter).
pub const RESPONSES_EVENT_INCOMPLETE: &str = "response.incomplete";

/// Map Chat `finish_reason` to Responses status, incomplete reason, and SSE event type.
///
/// Mirrors upstream `applyResponsesCompletionStatus` (#3249).
#[must_use]
pub fn apply_responses_completion_status(
    finish_reason: &str,
    has_tool_calls: bool,
) -> (&'static str, Option<&'static str>, &'static str) {
    let incomplete_reason = match finish_reason {
        CHAT_FINISH_FILTERED => Some(CHAT_FINISH_FILTERED),
        CHAT_FINISH_LENGTH if !has_tool_calls => Some("max_output_tokens"),
        _ => None,
    };
    match incomplete_reason {
        Some(reason) => ("incomplete", Some(reason), RESPONSES_EVENT_INCOMPLETE),
        None => ("completed", None, RESPONSES_EVENT_COMPLETED),
    }
}

/// True when the turn has usable output **or** hit a length / filter cap (settle without
/// visible output). Mirrors upstream `responsesHasOutputOrCap` (#3311, #3249).
#[must_use]
pub fn responses_has_output_or_cap(has_output: bool, finish_reason: Option<&str>) -> bool {
    has_output
        || finish_reason == Some(CHAT_FINISH_LENGTH)
        || finish_reason == Some(CHAT_FINISH_FILTERED)
}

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

/// Finalize-time failure for buffered translated completions.
///
/// Upstream `Finalize` returns either a parse/`translation failed` path (502
/// api_error) or the empty-completion error. Validate only surfaces the empty
/// path; invalid JSON skips validate and fails here.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BufferedFinalizeError {
    /// Body was not valid JSON (upstream `invalid JSON` → 502 translation failed).
    #[error("invalid JSON")]
    InvalidJson,
    /// Usable-output check failed.
    #[error(transparent)]
    Empty(#[from] EmptyCompletionError),
}

impl BufferedFinalizeError {
    /// HTTP status to surface (502 for both parse and empty paths).
    #[must_use]
    pub fn status(&self) -> u16 {
        match self {
            Self::InvalidJson => 502,
            Self::Empty(err) => err.status,
        }
    }

    /// OpenAI-shaped error body for the client.
    #[must_use]
    pub fn body(&self) -> String {
        match self {
            Self::InvalidJson => openai_error_body("api_error", "translation failed"),
            Self::Empty(err) => err.body.clone(),
        }
    }
}

/// Cached classification of a buffered Chat Completions body.
///
/// Mirrors upstream `bufferedChatCompletion`: one parse + empty check reused by
/// validate and finalize.
#[derive(Debug, Clone)]
pub struct BufferedChatCompletion {
    root: Option<Value>,
    parse_err: bool,
    empty_err: Option<EmptyCompletionError>,
}

impl BufferedChatCompletion {
    /// Parsed JSON root when the body was valid JSON.
    #[must_use]
    pub fn root(&self) -> Option<&Value> {
        self.root.as_ref()
    }

    /// True when the body was not valid JSON.
    #[must_use]
    pub fn has_parse_error(&self) -> bool {
        self.parse_err
    }

    /// Empty-completion error when the body has no usable assistant output.
    #[must_use]
    pub fn empty_error(&self) -> Option<&EmptyCompletionError> {
        self.empty_err.as_ref()
    }
}

/// Classify a buffered Chat Completions body (upstream `classifyBufferedChatCompletion`).
#[must_use]
pub fn classify_buffered_chat_completion(body: &[u8]) -> BufferedChatCompletion {
    let Ok(root) = serde_json::from_slice::<Value>(body) else {
        return BufferedChatCompletion {
            root: None,
            parse_err: true,
            empty_err: None,
        };
    };
    let choice = root.pointer("/choices/0");
    let has_output = chat_message_has_usable_output(choice.and_then(|c| c.get("message")));
    let finish_reason = choice
        .and_then(|c| c.get("finish_reason"))
        .and_then(Value::as_str);
    let empty_err = if responses_has_output_or_cap(has_output, finish_reason) {
        None
    } else {
        Some(EmptyCompletionError::openai())
    };
    BufferedChatCompletion {
        root: Some(root),
        parse_err: false,
        empty_err,
    }
}

/// Buffered translated Chat Completions body awaiting Responses settlement.
///
/// Solum MVP stand-in for upstream `ResponsesWriter` buffer fields used by
/// [`ValidateBufferedTranslatedCompletion`](BufferedTranslatedCompletion::validate),
/// including the shared classification cache from upstream #3295.
#[derive(Debug, Clone, Default)]
pub struct BufferedTranslatedCompletion {
    body: Vec<u8>,
    status_code: u16,
    passthrough: bool,
    streaming: bool,
    completion: Option<BufferedChatCompletion>,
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
        self.completion = None;
    }

    /// Mark native / passthrough Responses (skip translated-chat validation).
    pub fn set_passthrough(&mut self, passthrough: bool) {
        self.passthrough = passthrough;
        self.completion = None;
    }

    /// Mark streaming mode (skip buffered non-stream validation).
    pub fn set_streaming(&mut self, streaming: bool) {
        self.streaming = streaming;
        self.completion = None;
    }

    /// Replace the buffered upstream (translated chat) body bytes.
    pub fn set_body(&mut self, body: impl Into<Vec<u8>>) {
        self.body = body.into();
        self.completion = None;
    }

    /// Append bytes to the buffer (Write analogue). Invalidates classification.
    pub fn write_all(&mut self, data: &[u8]) {
        self.completion = None;
        self.body.extend_from_slice(data);
    }

    /// Clear attempt-scoped buffer + classification (upstream `ResetAttempt`).
    pub fn reset_attempt(&mut self) {
        self.body.clear();
        self.status_code = 0;
        self.completion = None;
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

    /// Shared classification for success-class buffered translated bodies.
    ///
    /// Returns `None` when validation/finalize should pass through the raw
    /// buffer (passthrough, streaming, or HTTP ≥ 400).
    pub fn buffered_translated_completion(&mut self) -> Option<&BufferedChatCompletion> {
        if self.passthrough || self.streaming || self.status_code >= 400 {
            return None;
        }
        if self.completion.is_none() {
            self.completion = Some(classify_buffered_chat_completion(&self.body));
        }
        self.completion.as_ref()
    }

    /// Mirrors upstream `ResponsesWriter.ValidateBufferedTranslatedCompletion`.
    ///
    /// Returns `Ok(())` when validation is skipped (passthrough, streaming,
    /// HTTP ≥ 400) or when classification has no empty error (including invalid
    /// JSON — parse failures surface only at [`Self::finalize_check`]).
    /// Returns [`EmptyCompletionError`] when a success-class buffered body has
    /// no assistant text and no named tool call.
    pub fn validate(&mut self) -> Result<(), EmptyCompletionError> {
        match self.buffered_translated_completion() {
            Some(completion) => match completion.empty_error() {
                Some(err) => Err(err.clone()),
                None => Ok(()),
            },
            None => Ok(()),
        }
    }

    /// Finalize-time check shared with rendering (upstream finalize path).
    ///
    /// Invalid JSON → [`BufferedFinalizeError::InvalidJson`]; empty usable
    /// output → [`BufferedFinalizeError::Empty`]. Skipped modes return `Ok`.
    pub fn finalize_check(&mut self) -> Result<(), BufferedFinalizeError> {
        let Some(completion) = self.buffered_translated_completion() else {
            return Ok(());
        };
        if completion.has_parse_error() {
            return Err(BufferedFinalizeError::InvalidJson);
        }
        if let Some(err) = completion.empty_error() {
            return Err(BufferedFinalizeError::Empty(err.clone()));
        }
        Ok(())
    }
}

/// Free-function form of upstream `ValidateBufferedTranslatedCompletion`.
pub fn validate_buffered_translated_completion(
    body: &[u8],
    status_code: u16,
    streaming: bool,
    passthrough: bool,
) -> Result<(), EmptyCompletionError> {
    let mut buf = BufferedTranslatedCompletion {
        body: body.to_vec(),
        status_code,
        passthrough,
        streaming,
        completion: None,
    };
    buf.validate()
}

/// True when a Chat Completions JSON body has usable assistant output.
#[must_use]
pub fn chat_completion_has_usable_output(body: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    if chat_message_has_usable_output(value.pointer("/choices/0/message")) {
        return true;
    }
    serde_json::from_slice::<OpenAiChatResponse>(body)
        .ok()
        .is_some_and(|r| openai_chat_has_usable_output(&r))
}

/// True when a Chat Completions `choices[0].message` JSON node is usable.
///
/// Upstream `chatMessageHasUsableOutput` (shared by settlement + rendering).
#[must_use]
pub fn chat_message_has_usable_output(choice: Option<&Value>) -> bool {
    let Some(choice) = choice else {
        return false;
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

/// Settlement-eligible check including length-capped empty turns (#3311).
#[must_use]
pub fn openai_chat_settles_responses(resp: &OpenAiChatResponse) -> bool {
    let Some(choice) = resp.choices.first() else {
        return false;
    };
    responses_has_output_or_cap(
        message_has_usable_output(&choice.message),
        choice.finish_reason.as_deref(),
    )
}

/// True when the first choice finished due to a length / max_tokens cap.
#[must_use]
pub fn openai_chat_finish_is_length(resp: &OpenAiChatResponse) -> bool {
    resp.choices
        .first()
        .and_then(|c| c.finish_reason.as_deref())
        == Some(CHAT_FINISH_LENGTH)
}

/// Incomplete reason for Responses when translating a Chat completion.
#[must_use]
pub fn openai_chat_responses_incomplete_reason(resp: &OpenAiChatResponse) -> Option<String> {
    let choice = resp.choices.first()?;
    let finish = choice.finish_reason.as_deref()?;
    let has_tool_calls = choice
        .message
        .tool_calls
        .as_ref()
        .is_some_and(|calls| calls.iter().any(|c| !c.function.name.is_empty()));
    let (_, reason, _) = apply_responses_completion_status(finish, has_tool_calls);
    reason.map(str::to_string)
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
    fn apply_responses_completion_status_matrix() {
        assert_eq!(
            apply_responses_completion_status("content_filter", false),
            (
                "incomplete",
                Some("content_filter"),
                RESPONSES_EVENT_INCOMPLETE
            )
        );
        assert_eq!(
            apply_responses_completion_status("length", false),
            (
                "incomplete",
                Some("max_output_tokens"),
                RESPONSES_EVENT_INCOMPLETE
            )
        );
        assert_eq!(
            apply_responses_completion_status("length", true),
            ("completed", None, RESPONSES_EVENT_COMPLETED)
        );
        assert_eq!(
            apply_responses_completion_status("stop", false),
            ("completed", None, RESPONSES_EVENT_COMPLETED)
        );
    }

    #[test]
    fn content_filter_without_visible_output_settles() {
        let body =
            br#"{"choices":[{"message":{"content":null},"finish_reason":"content_filter"}]}"#;
        let classified = classify_buffered_chat_completion(body);
        assert!(classified.empty_error().is_none());
    }

    #[test]
    fn length_cap_without_visible_output_settles() {
        let body = br#"{"choices":[{"message":{"content":null},"finish_reason":"length"}]}"#;
        assert!(!chat_completion_has_usable_output(body));
        let classified = classify_buffered_chat_completion(body);
        assert!(classified.empty_error().is_none());
        let mut buf = BufferedTranslatedCompletion::new();
        buf.set_status_code(200);
        buf.set_body(body.to_vec());
        assert!(buf.validate().is_ok());
        assert!(buf.finalize_check().is_ok());
    }

    #[test]
    fn reasoning_only_with_length_cap_settles() {
        let body = br#"{"choices":[{"message":{"role":"assistant","content":null,"reasoning_content":"thinking"},"finish_reason":"length"}]}"#;
        let classified = classify_buffered_chat_completion(body);
        assert!(classified.empty_error().is_none());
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

    #[test]
    fn buffered_invalid_json_fails_only_at_finalize() {
        let mut buf = BufferedTranslatedCompletion::new();
        buf.set_status_code(200);
        buf.write_all(br#"{"choices":["#);
        assert!(buf.validate().is_ok());
        let err = buf.finalize_check().expect_err("invalid JSON");
        assert_eq!(err, BufferedFinalizeError::InvalidJson);
        assert_eq!(err.status(), 502);
        assert!(err.body().contains("translation failed"));
        assert!(err.body().contains("api_error"));
    }

    #[test]
    fn buffered_classification_tracks_writes_and_reset() {
        let mut buf = BufferedTranslatedCompletion::new();
        buf.set_status_code(200);
        buf.write_all(br#"{"choices":["#);
        assert!(buf.validate().is_ok());

        buf.write_all(br#"{"message":{"content":null}}]}"#);
        let err = buf.validate().expect_err("empty after complete JSON");
        assert!(err.is_upstream_empty_completion());

        buf.reset_attempt();
        assert!(buf.validate().is_ok());
        buf.set_status_code(201);
        buf.write_all(br#"{"choices":[{"message":{"content":"retry answer"}}]}"#);
        assert!(buf.validate().is_ok());
        assert!(buf.finalize_check().is_ok());
        assert!(std::str::from_utf8(buf.body())
            .unwrap()
            .contains("retry answer"));
        assert_eq!(buf.status_code(), 201);
    }
}

//! Streaming translators between OpenAI and Anthropic SSE wire formats.

use bytes::Bytes;
use router_translate::{
    anthropic_event_to_openai_chunks, anthropic_sse_error_data, openai_chunk_to_anthropic_events,
    AnthropicStreamEvent, AnthropicToOpenAiStreamState, OpenAiChatChunk,
    OpenAiToAnthropicStreamState,
};
use serde_json::Value;

use crate::error::SseError;
use crate::parse::{encode_done, encode_frame, SseFrame, SseParser};

/// Incremental OpenAI chat SSE → Anthropic Messages SSE translator.
#[derive(Debug, Default)]
pub struct OpenAiToAnthropicSse {
    parser: SseParser,
    state: OpenAiToAnthropicStreamState,
    finished: bool,
    terminal_failure: Option<router_translate::OpenAiStreamFailure>,
}

impl OpenAiToAnthropicSse {
    /// Create a translator with empty state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Seed model / message id hints used on `message_start`.
    pub fn with_hints(mut self, message_id: impl Into<String>, model: impl Into<String>) -> Self {
        self.state.message_id = message_id.into();
        self.state.model = model.into();
        self
    }

    /// Push upstream OpenAI SSE bytes; returns Anthropic SSE frames to send.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Bytes>, SseError> {
        if let Some(failure) = self.terminal_failure.take() {
            return Err(stream_failure_sse_error(failure));
        }
        let frames = self.parser.push(chunk)?;
        let mut out = Vec::new();
        for frame in frames {
            out.extend(self.handle_frame(frame)?);
        }
        Ok(out)
    }

    /// Flush a trailing `[DONE]` / JSON frame at clean EOF.
    pub fn finish(&mut self) -> Result<Vec<Bytes>, SseError> {
        if let Some(failure) = self.terminal_failure.take() {
            return Err(stream_failure_sse_error(failure));
        }
        let mut out = Vec::new();
        if let Some(frame) = self.parser.finish()? {
            out.extend(self.handle_frame(frame)?);
        }
        Ok(out)
    }

    fn handle_frame(&mut self, frame: SseFrame) -> Result<Vec<Bytes>, SseError> {
        if frame.is_comment_only() {
            return Ok(Vec::new());
        }
        if frame.is_done() {
            self.finished = true;
            return Ok(Vec::new());
        }
        if frame.data.trim().is_empty() {
            return Ok(Vec::new());
        }
        let chunk: OpenAiChatChunk = serde_json::from_str(frame.data.trim())
            .map_err(|err| SseError::Parse(format!("openai chunk json: {err}")))?;
        let result = openai_chunk_to_anthropic_events(&mut self.state, &chunk)
            .map_err(|err| SseError::Translate(err.to_string()))?;
        let mut out: Vec<Bytes> = result
            .events
            .iter()
            .map(encode_anthropic_event)
            .collect();
        if let Some(failure) = result.stream_failure {
            let data = anthropic_sse_error_data(&failure);
            out.push(encode_frame(Some("error"), &data));
            self.terminal_failure = Some(failure);
        }
        Ok(out)
    }
}

fn stream_failure_sse_error(failure: router_translate::OpenAiStreamFailure) -> SseError {
    SseError::Failed(format!(
        "upstream stream error (HTTP {})",
        failure.status
    ))
}

/// Incremental Anthropic Messages SSE → OpenAI chat SSE translator.
#[derive(Debug, Default)]
pub struct AnthropicToOpenAiSse {
    parser: SseParser,
    state: AnthropicToOpenAiStreamState,
    emitted_done: bool,
}

impl AnthropicToOpenAiSse {
    /// Create a translator with empty state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Seed model / message id / created hints for emitted chunks.
    pub fn with_hints(
        mut self,
        message_id: impl Into<String>,
        model: impl Into<String>,
        created: i64,
    ) -> Self {
        self.state.message_id = message_id.into();
        self.state.model = model.into();
        self.state.created = created;
        self
    }

    /// Push upstream Anthropic SSE bytes; returns OpenAI SSE frames to send.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Bytes>, SseError> {
        let frames = self.parser.push(chunk)?;
        let mut out = Vec::new();
        for frame in frames {
            out.extend(self.handle_frame(frame)?);
        }
        Ok(out)
    }

    /// Flush a trailing complete JSON frame at clean EOF and emit `[DONE]` if needed.
    pub fn finish(&mut self) -> Result<Vec<Bytes>, SseError> {
        let mut out = Vec::new();
        if let Some(frame) = self.parser.finish()? {
            out.extend(self.handle_frame(frame)?);
        }
        if !self.emitted_done {
            self.emitted_done = true;
            out.push(encode_done());
        }
        Ok(out)
    }

    fn handle_frame(&mut self, frame: SseFrame) -> Result<Vec<Bytes>, SseError> {
        if frame.is_comment_only() || frame.data.trim().is_empty() {
            return Ok(Vec::new());
        }
        let event = parse_anthropic_event(&frame)?;
        let is_stop = matches!(event, AnthropicStreamEvent::MessageStop);
        let chunks = anthropic_event_to_openai_chunks(&mut self.state, &event)
            .map_err(|err| SseError::Translate(err.to_string()))?;
        let mut out: Vec<Bytes> = chunks
            .iter()
            .map(|c| {
                let data = serde_json::to_string(c).unwrap_or_else(|_| "{}".into());
                encode_frame(None, &data)
            })
            .collect();
        if is_stop && !self.emitted_done {
            self.emitted_done = true;
            out.push(encode_done());
        }
        Ok(out)
    }
}

fn parse_anthropic_event(frame: &SseFrame) -> Result<AnthropicStreamEvent, SseError> {
    let value: Value = serde_json::from_str(frame.data.trim())
        .map_err(|err| SseError::Parse(format!("anthropic event json: {err}")))?;
    // Prefer typed JSON; if `type` is missing, fall back to the SSE `event:` field.
    if value.get("type").is_none() {
        if let Some(event_name) = &frame.event {
            let mut obj = match value {
                Value::Object(map) => map,
                _ => {
                    return Err(SseError::Parse(
                        "anthropic event data must be an object".into(),
                    ))
                }
            };
            obj.insert("type".into(), Value::String(event_name.clone()));
            return serde_json::from_value(Value::Object(obj))
                .map_err(|err| SseError::Parse(format!("anthropic event: {err}")));
        }
    }
    serde_json::from_value(value).map_err(|err| SseError::Parse(format!("anthropic event: {err}")))
}

fn encode_anthropic_event(event: &AnthropicStreamEvent) -> Bytes {
    let data = serde_json::to_string(event).unwrap_or_else(|_| "{}".into());
    let event_name = match event {
        AnthropicStreamEvent::MessageStart { .. } => "message_start",
        AnthropicStreamEvent::ContentBlockStart { .. } => "content_block_start",
        AnthropicStreamEvent::ContentBlockDelta { .. } => "content_block_delta",
        AnthropicStreamEvent::ContentBlockStop { .. } => "content_block_stop",
        AnthropicStreamEvent::MessageDelta { .. } => "message_delta",
        AnthropicStreamEvent::MessageStop => "message_stop",
    };
    encode_frame(Some(event_name), &data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn openai_text_stream() -> Vec<&'static [u8]> {
        vec![
            b"data: {\"id\":\"chatcmpl_1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4.1-mini\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"},\"finish_reason\":null}]}\n\n",
            b"data: {\"id\":\"chatcmpl_1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4.1-mini\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi\"},\"finish_reason\":null}]}\n\n",
            b"data: {\"id\":\"chatcmpl_1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4.1-mini\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":2,\"completion_tokens\":1,\"total_tokens\":3}}\n\n",
            b"data: [DONE]\n\n",
        ]
    }

    #[test]
    fn openai_stream_error_before_output_is_upstream_failure() {
        let mut t = OpenAiToAnthropicSse::new().with_hints("msg_err", "gpt-4.1-mini");
        let err = t
            .push(concat!(
                r#"data: {"error":{"message":"upstream failed","code":"rate_limit_exceeded"}}"#,
                "\n\n"
            ).as_bytes())
            .expect_err("error before message_start must fail");
        let msg = err.to_string();
        assert!(
            msg.contains("429")
                || msg.contains("rate_limit")
                || msg.contains("Translate")
                || msg.contains("upstream"),
            "sse translate error: {msg}"
        );
    }

    #[test]
    fn openai_stream_error_after_text_emits_error_event() {
        let mut t = OpenAiToAnthropicSse::new().with_hints("msg_err2", "gpt-4.1-mini");
        let mut frames = t
            .push(
                b"data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4.1-mini\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":null}]}\n\n",
            )
            .unwrap();
        frames.extend(
            t.push(
                concat!(
                    r#"data: {"error":{"message":"upstream failed","type":"authentication_error"}}"#,
                    "\n\n"
                )
                .as_bytes(),
            )
            .unwrap(),
        );
        let joined = frames
            .iter()
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .collect::<String>();
        assert!(joined.contains("partial"));
        assert!(joined.contains("event: error"));
        assert!(!joined.contains("event: message_stop"));
        assert!(
            t.push(b"data: [DONE]\n\n").is_err(),
            "stream must stay failed after terminal upstream error"
        );
    }

    #[test]
    fn openai_to_anthropic_text_and_tool() {
        let mut t = OpenAiToAnthropicSse::new().with_hints("msg_x", "gpt-4.1-mini");
        let mut out = Vec::new();
        for chunk in openai_text_stream() {
            out.extend(t.push(chunk).unwrap());
        }
        out.extend(t.finish().unwrap());
        let joined = out
            .iter()
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .collect::<String>();
        assert!(joined.contains("event: message_start"));
        assert!(joined.contains("event: content_block_delta"));
        assert!(joined.contains("\"text\":\"Hi\""));
        assert!(joined.contains("event: message_stop"));

        // Tool-call path
        let mut t = OpenAiToAnthropicSse::new().with_hints("msg_tool", "gpt-4.1-mini");
        let tool_chunks: &[&[u8]] = &[
            b"data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4.1-mini\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"Read\",\"arguments\":\"\"}}]},\"finish_reason\":null}]}\n\n",
            b"data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4.1-mini\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"path\\\":\\\"a.rs\\\"}\"}}]},\"finish_reason\":null}]}\n\n",
            b"data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4.1-mini\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            b"data: [DONE]\n\n",
        ];
        let mut out = Vec::new();
        for chunk in tool_chunks {
            out.extend(t.push(chunk).unwrap());
        }
        let joined = out
            .iter()
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .collect::<String>();
        assert!(joined.contains("\"type\":\"tool_use\""));
        assert!(joined.contains("input_json_delta"));
        assert!(joined.contains("\"stop_reason\":\"tool_use\""));
    }

    #[test]
    fn anthropic_to_openai_text_tool_and_done() {
        let anthropic = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-haiku-4-5\",\"content\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":0}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Yo\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"Read\",\"input\":{}}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"p\\\":1}\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"input_tokens\":3,\"output_tokens\":4}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        );
        // Feed in awkward chunks
        let bytes = anthropic.as_bytes();
        let mut t = AnthropicToOpenAiSse::new().with_hints("msg_1", "claude-haiku-4-5", 42);
        let mut out = Vec::new();
        for piece in bytes.chunks(37) {
            out.extend(t.push(piece).unwrap());
        }
        out.extend(t.finish().unwrap());
        let joined = out
            .iter()
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .collect::<String>();
        assert!(joined.contains("chat.completion.chunk"));
        assert!(joined.contains("\"content\":\"Yo\""));
        assert!(joined.contains("tool_calls"));
        assert!(joined.contains("data: [DONE]"));
        assert!(joined.ends_with("data: [DONE]\n\n") || joined.contains("data: [DONE]\n\n"));
    }

    #[test]
    fn with_hints_seed_message_start_model() {
        let mut t = OpenAiToAnthropicSse::new().with_hints("msg_hint", "hint-model-x");
        let out = t
            .push(b"data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"ignored\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"},\"finish_reason\":null}]}\n\n")
            .unwrap();
        let joined = out
            .iter()
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .collect::<String>();
        // with_hints → Default::default() would leave model empty / default.
        assert!(
            joined.contains("\"model\":\"hint-model-x\""),
            "message_start must carry the hinted model, got {joined}"
        );
    }

    #[test]
    fn anthropic_skips_comment_and_empty_but_routes_text() {
        let mut t = AnthropicToOpenAiSse::new().with_hints("msg_1", "claude-haiku-4-5", 7);
        // Comment-only and empty-data frames must produce no OpenAI chunks.
        assert!(t.push(b": keepalive\n\n").unwrap().is_empty());
        assert!(t.push(b"event: ping\ndata:\n\n").unwrap().is_empty());

        // Non-stop frames must not synthesize DONE (kills `is_stop &&` → `||`).
        let start = t
            .push(
                concat!(
                    "event: message_start\n",
                    "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-haiku-4-5\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
                )
                .as_bytes(),
            )
            .unwrap();
        let start_joined = start
            .iter()
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .collect::<String>();
        assert!(
            !start_joined.contains("data: [DONE]"),
            "DONE must wait for message_stop"
        );

        let out = t
            .push(
                concat!(
                    "event: content_block_start\n",
                    "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                    "event: content_block_delta\n",
                    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi\"}}\n\n",
                    "event: content_block_stop\n",
                    "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
                    "event: message_stop\n",
                    "data: {\"type\":\"message_stop\"}\n\n",
                )
                .as_bytes(),
            )
            .unwrap();
        let joined = out
            .iter()
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .collect::<String>();
        assert!(joined.contains("\"content\":\"Hi\""));
        // message_stop must emit exactly one DONE (kills deleted ! on emitted_done).
        assert_eq!(joined.matches("data: [DONE]").count(), 1);

        // finish() must not emit a second DONE once stop already did.
        let trailing = t.finish().unwrap();
        let trailing_joined = trailing
            .iter()
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .collect::<String>();
        assert!(!trailing_joined.contains("data: [DONE]"));
    }

    #[test]
    fn anthropic_finish_emits_done_when_stream_omits_stop() {
        let mut t = AnthropicToOpenAiSse::new().with_hints("msg_2", "claude-haiku-4-5", 9);
        let _ = t
            .push(
                concat!(
                    "event: message_start\n",
                    "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_2\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-haiku-4-5\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
                    "event: content_block_start\n",
                    "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                    "event: content_block_delta\n",
                    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Yo\"}}\n\n",
                    "event: content_block_stop\n",
                    "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
                )
                .as_bytes(),
            )
            .unwrap();
        let out = t.finish().unwrap();
        let joined = out
            .iter()
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .collect::<String>();
        assert!(
            joined.contains("data: [DONE]"),
            "finish must synthesize DONE when message_stop never arrived"
        );
        assert_eq!(joined.matches("data: [DONE]").count(), 1);
    }
}

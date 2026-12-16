//! Token usage extraction from streaming SSE payloads.

use serde_json::Value;

use crate::parse::SseFrame;

/// Token usage extracted from streaming SSE payloads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StreamUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// OpenAI `prompt_tokens_details.cached_tokens` (0 when absent).
    pub cached_tokens: u64,
}

pub(crate) fn extract_usage_from_frame(frame: &SseFrame) -> Option<StreamUsage> {
    // `SseParser` already joins multiline `data:` fields; UsageExtractor uses
    // `parse_json_event` (join + TrimSpace) for the same accounting on raw buffers.
    if frame.data.trim().is_empty() || frame.is_done() {
        return None;
    }
    extract_usage_from_json(frame.data.trim())
}

pub(crate) fn extract_usage_from_json(payload: &str) -> Option<StreamUsage> {
    let value: Value = serde_json::from_str(payload.trim()).ok()?;
    if let Some(usage) = value.get("usage") {
        if let Some(input) = usage.get("prompt_tokens").and_then(Value::as_u64) {
            let output = usage
                .get("completion_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            return Some(StreamUsage {
                input_tokens: input,
                output_tokens: output,
                cached_tokens: openai_cached_tokens(usage),
            });
        }
        let input = usage
            .get("input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let output = usage
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if input > 0 || output > 0 {
            return Some(StreamUsage {
                input_tokens: input,
                output_tokens: output,
                cached_tokens: openai_cached_tokens(usage),
            });
        }
    }
    if let Some(usage) = value.get("message").and_then(|m| m.get("usage")) {
        let input = usage
            .get("input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let output = usage
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if input > 0 || output > 0 {
            return Some(StreamUsage {
                input_tokens: input,
                output_tokens: output,
                cached_tokens: 0,
            });
        }
    }
    None
}

pub(crate) fn openai_cached_tokens(usage: &Value) -> u64 {
    for key in ["prompt_tokens_details", "input_tokens_details"] {
        if let Some(cached) = usage
            .get(key)
            .and_then(|d| d.get("cached_tokens"))
            .and_then(Value::as_u64)
        {
            return cached;
        }
    }
    0
}

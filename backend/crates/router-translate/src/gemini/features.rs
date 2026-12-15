//! Gemini routing / last-message feature helpers.
//!
//! Ports the d634538 sibling fixes from `features_gemini.go` and
//! `user_prompt.go` so a model-role tool-result turn is not treated as an
//! assistant reply.

use serde_json::Value;

use crate::gemini::parts::{
    gemini_parts_have_tool_result, gemini_parts_text, gemini_response_part, gemini_tool_result_turn,
};
use crate::gemini::to_openai::gemini_system_text;

/// Kind of the last Gemini content entry for routing features.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeminiLastKind {
    Assistant,
    ToolResult,
    UserPrompt,
}

impl GeminiLastKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Assistant => "assistant",
            Self::ToolResult => "tool_result",
            Self::UserPrompt => "user_prompt",
        }
    }
}

/// Info about the last user-facing Gemini turn (may be a model-role tool result).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GeminiLastUserMessageInfo {
    pub has_text: bool,
    pub has_tool_result: bool,
    pub tool_result_count: u32,
    pub tool_result_bytes: usize,
    pub text: String,
}

/// Classify the last Gemini `contents[]` entry.
pub fn classify_last_message_gemini(msg: &Value) -> GeminiLastKind {
    let parts = msg.get("parts").unwrap_or(&Value::Null);
    let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
    if !parts.is_array() {
        return if role == "model" {
            GeminiLastKind::Assistant
        } else {
            GeminiLastKind::UserPrompt
        };
    }
    if role == "model" {
        return if gemini_tool_result_turn(parts) {
            GeminiLastKind::ToolResult
        } else {
            GeminiLastKind::Assistant
        };
    }
    if gemini_parts_have_tool_result(parts) {
        GeminiLastKind::ToolResult
    } else {
        GeminiLastKind::UserPrompt
    }
}

/// `LastKind` for a Gemini request body (`contents` array).
pub fn gemini_last_kind(body: &Value) -> Option<GeminiLastKind> {
    let contents = body.get("contents")?.as_array()?;
    let last = contents.last()?;
    Some(classify_last_message_gemini(last))
}

/// Last user / tool-result turn info for Gemini bodies.
pub fn gemini_last_user_message(body: &Value) -> GeminiLastUserMessageInfo {
    let Some(contents) = body.get("contents").and_then(Value::as_array) else {
        return GeminiLastUserMessageInfo::default();
    };

    let mut last_user: Option<&Value> = None;
    let mut last_user_is_tool_result = false;
    for msg in contents {
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
        let parts = msg.get("parts").unwrap_or(&Value::Null);
        if role == "user" {
            last_user = Some(msg);
            last_user_is_tool_result = false;
        } else if gemini_tool_result_turn(parts) {
            last_user = Some(msg);
            last_user_is_tool_result = true;
        }
    }

    let Some(last_user) = last_user else {
        return GeminiLastUserMessageInfo::default();
    };
    let Some(parts) = last_user.get("parts").and_then(Value::as_array) else {
        return GeminiLastUserMessageInfo::default();
    };

    let mut info = GeminiLastUserMessageInfo::default();
    let mut text = String::new();
    for part in parts {
        if let Some(response) = gemini_response_part(part) {
            info.has_tool_result = true;
            info.tool_result_count += 1;
            info.tool_result_bytes += response.to_string().len();
            continue;
        }
        if last_user_is_tool_result
            && part
                .get("thought")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            continue;
        }
        let Some(t) = part.get("text").and_then(Value::as_str) else {
            continue;
        };
        if t.is_empty() {
            continue;
        }
        info.has_text = true;
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(t);
    }
    if info.has_text {
        info.text = text;
    }
    info
}

/// Whether the Gemini request ends with a user prompt (not a tool result / model turn).
///
/// MVP: any non-empty text part counts as typed text (Claude Code injection
/// stripping is deferred; not required for the model-role tool-result cases).
pub fn gemini_ends_with_user_prompt(body: &Value) -> bool {
    let Some(contents) = body.get("contents").and_then(Value::as_array) else {
        return false;
    };
    let mut saw_typed_text = false;
    for msg in contents.iter().rev() {
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
        if role == "model" {
            return saw_typed_text;
        }
        let empty = Vec::new();
        let parts = msg.get("parts").and_then(Value::as_array).unwrap_or(&empty);
        for part in parts {
            if gemini_response_part(part).is_some() {
                return false;
            }
            if let Some(t) = part.get("text").and_then(Value::as_str) {
                if !t.trim().is_empty() {
                    saw_typed_text = true;
                }
            }
        }
    }
    saw_typed_text
}

/// Concatenated prompt text + message/tool counts for classifier inputs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GeminiRoutingPromptFacts {
    pub prompt_text: String,
    pub message_count: u32,
    pub assistant_tool_call_count: u32,
    pub has_images: bool,
    pub image_count: u32,
    pub last_kind: Option<GeminiLastKind>,
}

/// Extract classifier-oriented facts from a Gemini request body.
pub fn gemini_routing_prompt_facts(body: &Value) -> GeminiRoutingPromptFacts {
    let mut facts = GeminiRoutingPromptFacts::default();
    let mut prompt = String::new();
    if let Some(system) = gemini_system_text(body) {
        prompt.push_str(&system);
    }

    let Some(contents) = body.get("contents").and_then(Value::as_array) else {
        facts.prompt_text = prompt;
        return facts;
    };

    for msg in contents {
        facts.message_count += 1;
        let parts = msg.get("parts").unwrap_or(&Value::Null);
        let text = gemini_parts_text(parts);
        if !text.is_empty() {
            if !prompt.is_empty() {
                prompt.push('\n');
            }
            prompt.push_str(&text);
        }
        if msg.get("role").and_then(Value::as_str) == Some("model") {
            if let Some(arr) = parts.as_array() {
                facts.assistant_tool_call_count += arr
                    .iter()
                    .filter(|p| crate::gemini::parts::gemini_call_part(p).is_some())
                    .count() as u32;
            }
        }
        if let Some(arr) = parts.as_array() {
            for part in arr {
                if gemini_part_field_exists(part, "inlineData", "inline_data")
                    || gemini_part_field_exists(part, "fileData", "file_data")
                {
                    facts.image_count += 1;
                    facts.has_images = true;
                }
            }
        }
    }

    if let Some(last) = contents.last() {
        facts.last_kind = Some(classify_last_message_gemini(last));
    }
    facts.prompt_text = prompt;
    facts
}

fn gemini_part_field_exists(part: &Value, camel: &str, snake: &str) -> bool {
    crate::gemini::parts::gemini_part_field(part, camel, snake).is_some()
}

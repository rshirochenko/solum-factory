use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Normalized tool-choice kinds shared across formats.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolChoiceKind {
    Absent,
    Auto,
    Required,
    None,
    Named(String),
}

/// Anthropic `tool_choice` object.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AnthropicToolChoice {
    #[serde(rename = "type")]
    pub choice_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disable_parallel_tool_use: Option<bool>,
}

/// Parse Anthropic tool_choice into a normalized kind.
pub fn parse_anthropic_tool_choice(value: &Value) -> ToolChoiceKind {
    let Some(obj) = value.as_object() else {
        return ToolChoiceKind::Absent;
    };
    match obj.get("type").and_then(Value::as_str) {
        Some("auto") => ToolChoiceKind::Auto,
        Some("any") => ToolChoiceKind::Required,
        Some("none") => ToolChoiceKind::None,
        Some("tool") => obj
            .get("name")
            .and_then(Value::as_str)
            .filter(|n| !n.is_empty())
            .map(|n| ToolChoiceKind::Named(n.to_string()))
            .unwrap_or(ToolChoiceKind::Absent),
        _ => ToolChoiceKind::Absent,
    }
}

/// Parse OpenAI tool_choice (string or function object).
pub fn parse_openai_tool_choice(value: &Value) -> ToolChoiceKind {
    match value {
        Value::String(s) => match s.as_str() {
            "auto" => ToolChoiceKind::Auto,
            "required" => ToolChoiceKind::Required,
            "none" => ToolChoiceKind::None,
            _ => ToolChoiceKind::Absent,
        },
        Value::Object(obj) if obj.get("type").and_then(Value::as_str) == Some("function") => obj
            .get("function")
            .and_then(|f| f.get("name"))
            .and_then(Value::as_str)
            .filter(|n| !n.is_empty())
            .map(|n| ToolChoiceKind::Named(n.to_string()))
            .unwrap_or(ToolChoiceKind::Absent),
        _ => ToolChoiceKind::Absent,
    }
}

/// Anthropic tool_choice → OpenAI tool_choice JSON value.
pub fn anthropic_to_openai_tool_choice(value: &Value) -> Option<Value> {
    match parse_anthropic_tool_choice(value) {
        ToolChoiceKind::Auto => Some(Value::String("auto".into())),
        ToolChoiceKind::Required => Some(Value::String("required".into())),
        ToolChoiceKind::None => Some(Value::String("none".into())),
        ToolChoiceKind::Named(name) => Some(json!({
            "type": "function",
            "function": { "name": name }
        })),
        ToolChoiceKind::Absent => None,
    }
}

/// OpenAI tool_choice → Anthropic tool_choice JSON value.
pub fn openai_to_anthropic_tool_choice(value: &Value) -> Option<Value> {
    match parse_openai_tool_choice(value) {
        ToolChoiceKind::Auto => Some(json!({ "type": "auto" })),
        ToolChoiceKind::Required => Some(json!({ "type": "any" })),
        ToolChoiceKind::None => Some(json!({ "type": "none" })),
        ToolChoiceKind::Named(name) => Some(json!({ "type": "tool", "name": name })),
        ToolChoiceKind::Absent => None,
    }
}

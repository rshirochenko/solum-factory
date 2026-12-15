//! Gemini → normalized conversation messages + escalation role rewrite.
//!
//! Ports the d634538 sibling fixes so a tool-result-only model turn is
//! classified as a user/tool result rather than an assistant reply.

use serde_json::Value;

use crate::gemini::parts::{
    gemini_call_part, gemini_parts_text, gemini_parts_text_without_thoughts, gemini_response_part,
    gemini_tool_result_turn,
};
use crate::gemini::to_openai::gemini_system_text;

/// Normalized conversation message for routing / observability.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConversationMessage {
    pub role: String,
    pub text: String,
    pub tool_calls: Vec<ConversationToolCall>,
    pub tool_results: Vec<ConversationToolResult>,
}

/// Tool call summary extracted from Gemini parts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConversationToolCall {
    pub tool_use_id: String,
    pub name: String,
    pub input_json: String,
}

/// Tool result summary extracted from Gemini parts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConversationToolResult {
    pub tool_use_id: String,
    pub text: String,
}

/// Escalation observation roles (Gemini subset).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscalationRole {
    User,
    Assistant,
    Tool,
}

impl EscalationRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
        }
    }
}

/// Extract Gemini conversation messages with model-role tool-result rewrite.
pub fn gemini_conversation_messages(body: &Value) -> Vec<ConversationMessage> {
    let mut out = Vec::new();
    if let Some(system) = gemini_system_text(body) {
        let text = system.trim();
        if !text.is_empty() {
            out.push(ConversationMessage {
                role: "system".into(),
                text: text.to_string(),
                ..ConversationMessage::default()
            });
        }
    }

    let Some(contents) = body.get("contents").and_then(Value::as_array) else {
        return out;
    };

    for msg in contents {
        let parts = msg.get("parts").unwrap_or(&Value::Null);
        let mut role = msg
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        match role.as_str() {
            "model" => role = "assistant".into(),
            "" => role = "user".into(),
            _ => {}
        }

        let mut text = gemini_parts_text(parts);
        if role == "assistant" && gemini_tool_result_turn(parts) {
            role = "user".into();
            text = gemini_parts_text_without_thoughts(parts);
        }

        out.push(ConversationMessage {
            role,
            text: text.trim().to_string(),
            tool_calls: gemini_tool_calls(parts),
            tool_results: gemini_tool_results(parts),
        });
    }
    out
}

/// Rewrite an escalation role for Gemini: tool-result-only model → Tool.
pub fn escalation_gemini_message_role(role: EscalationRole, parts: &Value) -> EscalationRole {
    if role != EscalationRole::Assistant {
        return role;
    }
    if gemini_tool_result_turn(parts) {
        EscalationRole::Tool
    } else {
        role
    }
}

/// Map Gemini content role string → escalation role, then apply tool-result rewrite.
pub fn gemini_escalation_role_for_content(msg: &Value) -> EscalationRole {
    let role = match msg.get("role").and_then(Value::as_str).unwrap_or("") {
        "model" => EscalationRole::Assistant,
        _ => EscalationRole::User,
    };
    let parts = msg.get("parts").unwrap_or(&Value::Null);
    escalation_gemini_message_role(role, parts)
}

fn gemini_tool_calls(parts: &Value) -> Vec<ConversationToolCall> {
    let Some(arr) = parts.as_array() else {
        return Vec::new();
    };
    let mut calls = Vec::new();
    for part in arr {
        let Some(call) = gemini_call_part(part) else {
            continue;
        };
        let name = call
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if name.is_empty() {
            continue;
        }
        let args = call
            .get("args")
            .or_else(|| call.get("arguments"))
            .cloned()
            .unwrap_or(Value::Null);
        calls.push(ConversationToolCall {
            tool_use_id: name.clone(),
            name,
            input_json: args.to_string(),
        });
    }
    calls
}

fn gemini_tool_results(parts: &Value) -> Vec<ConversationToolResult> {
    let Some(arr) = parts.as_array() else {
        return Vec::new();
    };
    let mut results = Vec::new();
    for part in arr {
        let Some(resp) = gemini_response_part(part) else {
            continue;
        };
        results.push(ConversationToolResult {
            tool_use_id: resp
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string(),
            text: gemini_function_response_text(resp).trim().to_string(),
        });
    }
    results
}

fn gemini_function_response_text(resp: &Value) -> String {
    let Some(response) = resp.get("response") else {
        return String::new();
    };
    if let Some(result) = response.get("result") {
        return match result {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
    }
    if let Some(output) = response.get("output") {
        return match output {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
    }
    response.to_string()
}

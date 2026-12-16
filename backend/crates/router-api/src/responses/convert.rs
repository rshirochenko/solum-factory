//! Responses ↔ Chat Completions conversion helpers.

use router_translate::{
    openai_chat_finish_is_length, OpenAiChatMessage, OpenAiChatRequest, OpenAiChatResponse,
    OpenAiMessageContent, OpenAiTool, OpenAiUsage,
};
use serde_json::{json, Value};
use uuid::Uuid;

use super::errors::ResponsesError;
use super::types::{
    ResponsesContentPart, ResponsesIncompleteDetails, ResponsesInput, ResponsesOutputItem,
    ResponsesRequest, ResponsesResponse, ResponsesUsage,
};
use crate::route::RouteHttpRequest;

pub(super) struct UpstreamCompletion {
    pub(super) text: String,
    pub(super) usage: Option<ResponsesUsage>,
    /// When set, Responses status is `incomplete` with this reason (length cap).
    pub(super) incomplete_reason: Option<String>,
    /// Optional reasoning text preserved on length-capped settles.
    pub(super) reasoning: Option<String>,
    /// Native OpenAI Responses passthrough body (previous_response_id path).
    pub(super) native_body: Option<Value>,
}

pub(super) fn responses_to_chat_request(
    body: &ResponsesRequest,
) -> Result<OpenAiChatRequest, ResponsesError> {
    let mut messages = Vec::new();
    if let Some(instructions) = body
        .instructions
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        messages.push(OpenAiChatMessage {
            role: "system".into(),
            content: Some(OpenAiMessageContent::Text(instructions.to_string())),
            tool_calls: None,
            tool_call_id: None,
            name: None,
            reasoning_content: None,
        });
    }

    match &body.input {
        ResponsesInput::Text(text) => {
            messages.push(OpenAiChatMessage {
                role: "user".into(),
                content: Some(OpenAiMessageContent::Text(text.clone())),
                tool_calls: None,
                tool_call_id: None,
                name: None,
                reasoning_content: None,
            });
        }
        ResponsesInput::Items(items) => {
            for item in items {
                messages.push(message_from_input_item(item)?);
            }
            if messages
                .iter()
                .all(|m| m.role.eq_ignore_ascii_case("system"))
            {
                return Err(ResponsesError::BadRequest(
                    "responses input items must include at least one non-system message".into(),
                ));
            }
        }
    }

    if messages.is_empty() {
        return Err(ResponsesError::BadRequest(
            "responses input must not be empty".into(),
        ));
    }

    let tools = body.tools.as_ref().map(|tools| {
        tools
            .iter()
            .filter_map(|t| serde_json::from_value::<OpenAiTool>(t.clone()).ok())
            .collect::<Vec<_>>()
    });

    Ok(OpenAiChatRequest {
        model: body.model.clone(),
        messages,
        tools: tools.filter(|t| !t.is_empty()),
        max_tokens: body.max_output_tokens,
        max_completion_tokens: body.max_output_tokens,
        stream: Some(false),
        ..Default::default()
    })
}

fn message_from_input_item(item: &Value) -> Result<OpenAiChatMessage, ResponsesError> {
    let role = item
        .get("role")
        .and_then(|r| r.as_str())
        .unwrap_or("user")
        .to_string();

    let content = match item.get("content") {
        None => None,
        Some(Value::String(s)) => Some(OpenAiMessageContent::Text(s.clone())),
        Some(Value::Array(parts)) => {
            let mut text = String::new();
            for part in parts {
                let part_type = part
                    .get("type")
                    .and_then(|t| t.as_str())
                    .unwrap_or("input_text");
                if matches!(part_type, "input_text" | "output_text" | "text") {
                    if let Some(chunk) = part.get("text").and_then(|t| t.as_str()) {
                        text.push_str(chunk);
                    }
                }
            }
            Some(OpenAiMessageContent::Text(text))
        }
        Some(other) => {
            return Err(ResponsesError::BadRequest(format!(
                "unsupported responses input content: {other}"
            )))
        }
    };

    Ok(OpenAiChatMessage {
        role,
        content,
        tool_calls: None,
        tool_call_id: None,
        name: None,
        reasoning_content: None,
    })
}

pub(super) fn route_fields_from_responses(body: &ResponsesRequest) -> RouteHttpRequest {
    let messages = match &body.input {
        ResponsesInput::Text(text) => Some(vec![json!({
            "role": "user",
            "content": text,
        })]),
        ResponsesInput::Items(items) => Some(items.clone()),
    };
    let mut prompt = None;
    if let ResponsesInput::Text(text) = &body.input {
        prompt = Some(text.clone());
    }
    RouteHttpRequest {
        messages,
        prompt,
        model: body.model.clone(),
        tools: body.tools.clone(),
        strategy: body.strategy.clone(),
        ..Default::default()
    }
}

pub(super) fn build_responses_body(
    completion: UpstreamCompletion,
    model: &str,
    metadata: Option<Value>,
) -> ResponsesResponse {
    if let Some(native) = completion.native_body {
        if let Ok(mut mapped) = serde_json::from_value::<ResponsesResponse>(native.clone()) {
            if mapped.metadata.is_none() {
                mapped.metadata = metadata;
            }
            return mapped;
        }
        // Fall through to MVP shaping when native JSON is not MVP-shaped.
        let _ = native;
    }

    let incomplete =
        completion
            .incomplete_reason
            .as_ref()
            .map(|reason| ResponsesIncompleteDetails {
                reason: reason.clone(),
            });
    let status = if incomplete.is_some() {
        "incomplete"
    } else {
        "completed"
    };

    let mut output = Vec::new();
    if let Some(reasoning) = completion
        .reasoning
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        output.push(ResponsesOutputItem {
            item_type: "reasoning".into(),
            id: format!("rs_{}", Uuid::new_v4().simple()),
            role: "assistant".into(),
            content: vec![ResponsesContentPart {
                part_type: "reasoning_text".into(),
                text: reasoning.to_string(),
            }],
            status: Some(status.into()),
        });
    }
    if !completion.text.is_empty() || incomplete.is_none() {
        let message_id = format!("msg_{}", Uuid::new_v4().simple());
        output.push(ResponsesOutputItem {
            item_type: "message".into(),
            id: message_id,
            role: "assistant".into(),
            content: vec![ResponsesContentPart {
                part_type: "output_text".into(),
                text: completion.text,
            }],
            status: Some(status.into()),
        });
    }

    ResponsesResponse {
        id: format!("resp_{}", Uuid::new_v4().simple()),
        object: "response".into(),
        status: status.into(),
        model: model.to_string(),
        output,
        incomplete_details: incomplete,
        usage: completion.usage,
        metadata,
    }
}

/// Build a native OpenAI Responses JSON body from the typed request.
pub(super) fn native_responses_request_body(body: &ResponsesRequest, model: &str) -> Value {
    let mut value = serde_json::Map::new();
    value.insert("model".into(), Value::String(model.to_string()));
    match &body.input {
        ResponsesInput::Text(text) => {
            value.insert("input".into(), Value::String(text.clone()));
        }
        ResponsesInput::Items(items) => {
            value.insert("input".into(), Value::Array(items.clone()));
        }
    }
    if let Some(instructions) = &body.instructions {
        value.insert("instructions".into(), Value::String(instructions.clone()));
    }
    if let Some(max) = body.max_output_tokens {
        value.insert("max_output_tokens".into(), json!(max));
    }
    if let Some(tools) = &body.tools {
        value.insert("tools".into(), Value::Array(tools.clone()));
    }
    if let Some(metadata) = &body.metadata {
        value.insert("metadata".into(), metadata.clone());
    }
    if let Some(prev) = body
        .previous_response_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        value.insert(
            "previous_response_id".into(),
            Value::String(prev.to_string()),
        );
    }
    value.insert("stream".into(), Value::Bool(false));
    Value::Object(value)
}

pub(super) fn extract_openai_text(chat: &OpenAiChatResponse) -> String {
    chat.choices
        .first()
        .and_then(|c| c.message.content.as_ref())
        .map(|content| match content {
            OpenAiMessageContent::Text(text) => text.clone(),
            OpenAiMessageContent::Parts(parts) => parts
                .iter()
                .filter_map(|p| match p {
                    router_translate::openai::OpenAiContentPart::Text { text } => {
                        Some(text.as_str())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(""),
        })
        .unwrap_or_default()
}

pub(super) fn extract_openai_reasoning(chat: &OpenAiChatResponse) -> Option<String> {
    chat.choices
        .first()
        .and_then(|c| c.message.reasoning_content.clone())
        .filter(|s| !s.is_empty())
}

pub(super) fn completion_from_openai_chat(chat: OpenAiChatResponse) -> UpstreamCompletion {
    let incomplete_reason = openai_chat_finish_is_length(&chat).then(|| "max_output_tokens".into());
    let text = extract_openai_text(&chat);
    let reasoning = extract_openai_reasoning(&chat);
    UpstreamCompletion {
        text,
        usage: chat.usage.map(usage_from_openai),
        incomplete_reason,
        reasoning,
        native_body: None,
    }
}

pub(super) fn usage_from_openai(usage: OpenAiUsage) -> ResponsesUsage {
    let total = if usage.total_tokens > 0 {
        usage.total_tokens
    } else {
        usage.prompt_tokens.saturating_add(usage.completion_tokens)
    };
    ResponsesUsage {
        input_tokens: usage.prompt_tokens,
        output_tokens: usage.completion_tokens,
        total_tokens: total,
    }
}

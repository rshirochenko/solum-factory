//! Responses ↔ Chat Completions conversion helpers.

use router_translate::{
    OpenAiChatMessage, OpenAiChatRequest, OpenAiChatResponse, OpenAiMessageContent, OpenAiTool,
    OpenAiUsage,
};
use serde_json::{json, Value};
use uuid::Uuid;

use super::errors::ResponsesError;
use super::types::{
    ResponsesContentPart, ResponsesInput, ResponsesOutputItem, ResponsesRequest, ResponsesResponse,
    ResponsesUsage,
};
use crate::route::RouteHttpRequest;

pub(super) struct UpstreamCompletion {
    pub(super) text: String,
    pub(super) usage: Option<ResponsesUsage>,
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
    let message_id = format!("msg_{}", Uuid::new_v4().simple());
    ResponsesResponse {
        id: format!("resp_{}", Uuid::new_v4().simple()),
        object: "response".into(),
        status: "completed".into(),
        model: model.to_string(),
        output: vec![ResponsesOutputItem {
            item_type: "message".into(),
            id: message_id,
            role: "assistant".into(),
            content: vec![ResponsesContentPart {
                part_type: "output_text".into(),
                text: completion.text,
            }],
            status: Some("completed".into()),
        }],
        usage: completion.usage,
        metadata,
    }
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

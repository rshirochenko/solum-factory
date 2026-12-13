use crate::anthropic::{
    AnthropicContentBlock, AnthropicMessagesResponse, AnthropicUsage,
};
use crate::error::TranslateError;
use crate::openai::{
    OpenAiChatMessage, OpenAiChatResponse, OpenAiChoice, OpenAiMessageContent, OpenAiToolCall,
    OpenAiToolCallFunction, OpenAiUsage,
};
use serde_json::{json, Value};

/// Translate Anthropic Messages response → OpenAI Chat Completions response.
pub fn anthropic_to_openai_response(
    resp: &AnthropicMessagesResponse,
    request_model: Option<&str>,
) -> Result<OpenAiChatResponse, TranslateError> {
    let model = client_facing_model(request_model, &resp.model);
    let (message, tool_count) = openai_message_from_anthropic_content(&resp.content);
    let finish_reason = reconciled_chat_tool_finish(
        map_anthropic_stop_reason(resp.stop_reason.as_deref()),
        tool_count,
    );
    let usage = resp
        .usage
        .as_ref()
        .map(openai_usage_from_anthropic)
        .unwrap_or_default();

    Ok(OpenAiChatResponse {
        id: resp.id.clone(),
        object: "chat.completion".into(),
        created: None,
        model,
        choices: vec![OpenAiChoice {
            index: 0,
            message,
            finish_reason: Some(finish_reason),
        }],
        usage: Some(usage),
    })
}

/// Translate OpenAI Chat Completions response → Anthropic Messages response.
pub fn openai_to_anthropic_response(
    resp: &OpenAiChatResponse,
    request_model: Option<&str>,
) -> Result<AnthropicMessagesResponse, TranslateError> {
    let choice = resp
        .choices
        .first()
        .ok_or_else(|| TranslateError::MissingField("choices[0]".into()))?;
    let model = client_facing_model(request_model, &resp.model);

    let mut finish_reason = choice.finish_reason.clone().unwrap_or_default();
    let content = anthropic_content_from_openai_message(&choice.message)?;
    let has_tools = content
        .iter()
        .any(|b| matches!(b, AnthropicContentBlock::ToolUse { .. }));
    if has_tools {
        finish_reason = "tool_calls".into();
    } else if finish_reason == "tool_calls" {
        finish_reason = "stop".into();
    }

    let usage = resp
        .usage
        .as_ref()
        .map(anthropic_usage_from_openai)
        .unwrap_or_default();

    Ok(AnthropicMessagesResponse {
        id: if resp.id.is_empty() {
            "msg_translated".into()
        } else {
            resp.id.clone()
        },
        response_type: "message".into(),
        role: "assistant".into(),
        model,
        content,
        stop_reason: Some(openai_finish_to_anthropic_stop_reason(&finish_reason)),
        stop_sequence: None,
        usage: Some(usage),
    })
}

/// Map Anthropic `stop_reason` → OpenAI `finish_reason` (pre-reconciliation).
pub fn map_anthropic_stop_reason(reason: Option<&str>) -> String {
    match reason.unwrap_or_default() {
        "end_turn" => "stop".into(),
        "max_tokens" => "length".into(),
        "stop_sequence" => "stop".into(),
        "tool_use" => "tool_calls".into(),
        "refusal" => "content_filter".into(),
        _ => "stop".into(),
    }
}

/// Map OpenAI `finish_reason` → Anthropic `stop_reason`.
pub fn openai_finish_to_anthropic_stop_reason(reason: &str) -> String {
    match reason {
        "length" => "max_tokens".into(),
        "tool_calls" => "tool_use".into(),
        "stop" | "" => "end_turn".into(),
        _ => "end_turn".into(),
    }
}

/// Reconcile finish_reason with accepted tool-call count (upstream parity).
pub fn reconciled_chat_tool_finish(reason: String, accepted: usize) -> String {
    if reason == "length" || reason == "content_filter" {
        return reason;
    }
    if accepted > 0 {
        return "tool_calls".into();
    }
    if reason == "tool_calls" {
        return "stop".into();
    }
    reason
}

fn openai_message_from_anthropic_content(
    content: &[AnthropicContentBlock],
) -> (OpenAiChatMessage, usize) {
    let mut text_parts = Vec::new();
    let mut thinking_parts = Vec::new();
    let mut tool_calls = Vec::new();

    for block in content {
        match block {
            AnthropicContentBlock::Text { text } if !text.is_empty() => {
                text_parts.push(text.clone());
            }
            AnthropicContentBlock::Thinking { thinking } if !thinking.is_empty() => {
                thinking_parts.push(thinking.clone());
            }
            AnthropicContentBlock::ToolUse { id, name, input } => {
                tool_calls.push(OpenAiToolCall {
                    id: id.clone(),
                    call_type: "function".into(),
                    function: OpenAiToolCallFunction {
                        name: name.clone(),
                        arguments: serde_json::to_string(input).unwrap_or_else(|_| "{}".into()),
                    },
                    index: None,
                });
            }
            _ => {}
        }
    }

    let message = OpenAiChatMessage {
        role: "assistant".into(),
        content: if text_parts.is_empty() {
            None
        } else {
            Some(OpenAiMessageContent::Text(text_parts.join("")))
        },
        tool_calls: if tool_calls.is_empty() {
            None
        } else {
            Some(tool_calls.clone())
        },
        tool_call_id: None,
        name: None,
        reasoning_content: if thinking_parts.is_empty() {
            None
        } else {
            Some(thinking_parts.join(""))
        },
    };
    (message, tool_calls.len())
}

fn anthropic_content_from_openai_message(
    message: &OpenAiChatMessage,
) -> Result<Vec<AnthropicContentBlock>, TranslateError> {
    let mut blocks = Vec::new();
    if let Some(reasoning) = &message.reasoning_content {
        if !reasoning.is_empty() {
            blocks.push(AnthropicContentBlock::Thinking {
                thinking: reasoning.clone(),
            });
        }
    }
    if let Some(content) = &message.content {
        let text = content.as_text();
        if !text.is_empty() {
            blocks.push(AnthropicContentBlock::Text { text });
        }
    }
    if let Some(tool_calls) = &message.tool_calls {
        for tc in tool_calls {
            let input = parse_arguments(&tc.function.arguments);
            blocks.push(AnthropicContentBlock::ToolUse {
                id: tc.id.clone(),
                name: tc.function.name.clone(),
                input,
            });
        }
    }
    Ok(blocks)
}

fn parse_arguments(raw: &str) -> Value {
    if raw.is_empty() {
        return json!({});
    }
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(map)) => Value::Object(map),
        Ok(_) | Err(_) => json!({}),
    }
}

fn openai_usage_from_anthropic(u: &AnthropicUsage) -> OpenAiUsage {
    OpenAiUsage {
        prompt_tokens: u.input_tokens,
        completion_tokens: u.output_tokens,
        total_tokens: u.input_tokens.saturating_add(u.output_tokens),
        prompt_tokens_details: None,
        completion_tokens_details: None,
    }
}

fn anthropic_usage_from_openai(u: &OpenAiUsage) -> AnthropicUsage {
    AnthropicUsage {
        input_tokens: u.prompt_tokens,
        output_tokens: u.completion_tokens,
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
    }
}

fn client_facing_model(request_model: Option<&str>, upstream: &str) -> String {
    request_model
        .filter(|m| !m.is_empty())
        .unwrap_or(upstream)
        .to_string()
}

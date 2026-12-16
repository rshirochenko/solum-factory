use crate::anthropic::{
    AnthropicContentBlock, AnthropicImageSource, AnthropicMessage, AnthropicMessageContent,
    AnthropicMessagesRequest, ToolResultContent,
};
use crate::error::TranslateError;
use crate::openai::{
    OpenAiChatMessage, OpenAiChatRequest, OpenAiContentPart, OpenAiImageUrl, OpenAiMessageContent,
    OpenAiStop, OpenAiToolCall, OpenAiToolCallFunction,
};
use crate::tool_choice::anthropic_to_openai_tool_choice;
use crate::tool_result_order::{reorder_tool_result_blocks, AnthropicCalls};
use crate::tools::{anthropic_tools_to_openai, OpenAiToolEmitOptions};

const TOOL_RESULT_ERROR_MARKER: &str = "[tool error]";

/// Options controlling Anthropic → OpenAI request emission.
#[derive(Debug, Clone, Default)]
pub struct AnthropicToOpenAiOptions {
    pub target_model: Option<String>,
    pub strict_tools: bool,
}

/// Translate Anthropic Messages request → OpenAI Chat Completions request.
pub fn anthropic_to_openai_request(
    req: &AnthropicMessagesRequest,
    opts: &AnthropicToOpenAiOptions,
) -> Result<OpenAiChatRequest, TranslateError> {
    let mut messages = Vec::new();

    if let Some(system) = &req.system {
        let text = system.flatten();
        if !text.is_empty() {
            messages.push(OpenAiChatMessage {
                role: "system".into(),
                content: Some(OpenAiMessageContent::Text(text)),
                tool_calls: None,
                tool_call_id: None,
                name: None,
                reasoning_content: None,
            });
        }
    }

    // Track tool_use call positions so parallel tool_result blocks emit in
    // call order (upstream #3310), not completion order.
    let mut calls = AnthropicCalls::default();
    for msg in &req.messages {
        calls.begin_message(&msg.role);
        match msg.role.as_str() {
            "assistant" => {
                calls.add_from_assistant(msg);
                messages.push(translate_assistant_from_anthropic(msg)?);
            }
            _ => messages.extend(translate_user_from_anthropic(msg, &mut calls)?),
        }
    }

    let tools = match &req.tools {
        Some(t) => Some(anthropic_tools_to_openai(
            t,
            OpenAiToolEmitOptions {
                strict: opts.strict_tools,
            },
        )?),
        None => None,
    };

    let tool_choice = req
        .tool_choice
        .as_ref()
        .and_then(anthropic_to_openai_tool_choice);

    let stop = req
        .stop_sequences
        .as_ref()
        .map(|seqs| OpenAiStop::Many(seqs.clone()));

    Ok(OpenAiChatRequest {
        model: opts.target_model.clone().or_else(|| req.model.clone()),
        messages,
        tools,
        tool_choice,
        max_tokens: req.max_tokens,
        max_completion_tokens: None,
        temperature: req.temperature,
        top_p: req.top_p,
        stop,
        stream: req.stream,
        parallel_tool_calls: None,
    })
}

fn translate_assistant_from_anthropic(
    msg: &AnthropicMessage,
) -> Result<OpenAiChatMessage, TranslateError> {
    match &msg.content {
        AnthropicMessageContent::Text(text) => Ok(OpenAiChatMessage {
            role: "assistant".into(),
            content: Some(OpenAiMessageContent::Text(text.clone())),
            tool_calls: None,
            tool_call_id: None,
            name: None,
            reasoning_content: None,
        }),
        AnthropicMessageContent::Blocks(blocks) => {
            let mut text_parts = Vec::new();
            let mut tool_calls = Vec::new();
            for block in blocks {
                match block {
                    AnthropicContentBlock::Text { text } if !text.is_empty() => {
                        text_parts.push(text.clone());
                    }
                    AnthropicContentBlock::ToolUse { id, name, input } => {
                        tool_calls.push(OpenAiToolCall {
                            id: id.clone(),
                            call_type: "function".into(),
                            function: OpenAiToolCallFunction {
                                name: name.clone(),
                                arguments: serde_json::to_string(input)
                                    .unwrap_or_else(|_| "{}".into()),
                            },
                            index: None,
                        });
                    }
                    _ => {}
                }
            }
            let content = if !text_parts.is_empty() {
                Some(OpenAiMessageContent::Text(text_parts.join("\n")))
            } else if !tool_calls.is_empty() {
                None
            } else {
                Some(OpenAiMessageContent::Text(String::new()))
            };
            Ok(OpenAiChatMessage {
                role: "assistant".into(),
                content,
                tool_calls: if tool_calls.is_empty() {
                    None
                } else {
                    Some(tool_calls)
                },
                tool_call_id: None,
                name: None,
                reasoning_content: None,
            })
        }
    }
}

fn translate_user_from_anthropic(
    msg: &AnthropicMessage,
    calls: &mut AnthropicCalls,
) -> Result<Vec<OpenAiChatMessage>, TranslateError> {
    match &msg.content {
        AnthropicMessageContent::Text(text) => Ok(vec![OpenAiChatMessage {
            role: "user".into(),
            content: Some(OpenAiMessageContent::Text(text.clone())),
            tool_calls: None,
            tool_call_id: None,
            name: None,
            reasoning_content: None,
        }]),
        AnthropicMessageContent::Blocks(blocks) => {
            let owned_blocks;
            let blocks = match reorder_tool_result_blocks(blocks, calls) {
                Some(reordered) => {
                    owned_blocks = reordered;
                    owned_blocks.as_slice()
                }
                None => blocks.as_slice(),
            };
            let mut out = Vec::new();
            let mut user_parts = Vec::new();
            for block in blocks {
                match block {
                    AnthropicContentBlock::ToolResult {
                        tool_use_id,
                        content,
                        is_error,
                    } => {
                        let mut text = content
                            .as_ref()
                            .map(ToolResultContent::as_text)
                            .unwrap_or_default();
                        if is_error.unwrap_or(false) {
                            text = if text.is_empty() {
                                TOOL_RESULT_ERROR_MARKER.to_string()
                            } else {
                                format!("{TOOL_RESULT_ERROR_MARKER} {text}")
                            };
                        }
                        out.push(OpenAiChatMessage {
                            role: "tool".into(),
                            content: Some(OpenAiMessageContent::Text(text)),
                            tool_calls: None,
                            tool_call_id: Some(tool_use_id.clone()),
                            name: None,
                            reasoning_content: None,
                        });
                        if let Some(ToolResultContent::Blocks(inner)) = content {
                            for nested in inner {
                                if let AnthropicContentBlock::Image { source } = nested {
                                    if let Some(part) = image_to_openai_part(source) {
                                        user_parts.push(part);
                                    }
                                }
                            }
                        }
                    }
                    AnthropicContentBlock::Text { text } => {
                        user_parts.push(OpenAiContentPart::Text { text: text.clone() });
                    }
                    AnthropicContentBlock::Image { source } => {
                        if let Some(part) = image_to_openai_part(source) {
                            user_parts.push(part);
                        }
                    }
                    _ => {}
                }
            }
            if user_parts.len() == 1 {
                if let OpenAiContentPart::Text { text } = &user_parts[0] {
                    out.push(OpenAiChatMessage {
                        role: "user".into(),
                        content: Some(OpenAiMessageContent::Text(text.clone())),
                        tool_calls: None,
                        tool_call_id: None,
                        name: None,
                        reasoning_content: None,
                    });
                    return Ok(out);
                }
            }
            if !user_parts.is_empty() {
                out.push(OpenAiChatMessage {
                    role: "user".into(),
                    content: Some(OpenAiMessageContent::Parts(user_parts)),
                    tool_calls: None,
                    tool_call_id: None,
                    name: None,
                    reasoning_content: None,
                });
            }
            Ok(out)
        }
    }
}

fn image_to_openai_part(source: &AnthropicImageSource) -> Option<OpenAiContentPart> {
    let url = match source {
        AnthropicImageSource::Base64 { media_type, data } => {
            format!("data:{media_type};base64,{data}")
        }
        AnthropicImageSource::Url { url } => url.clone(),
    };
    Some(OpenAiContentPart::ImageUrl {
        image_url: OpenAiImageUrl { url },
    })
}

use crate::anthropic::{
    AnthropicContentBlock, AnthropicImageSource, AnthropicMessage, AnthropicMessageContent,
    AnthropicMessagesRequest, AnthropicSystem, ToolResultContent,
};
use crate::anthropic_sampling::apply_anthropic_sampling;
use crate::error::TranslateError;
use crate::openai::{
    OpenAiChatMessage, OpenAiChatRequest, OpenAiContentPart, OpenAiImageUrl, OpenAiMessageContent,
    OpenAiStop, OpenAiToolCall, OpenAiToolCallFunction,
};
use crate::tool_choice::{anthropic_to_openai_tool_choice, openai_to_anthropic_tool_choice};
use crate::tool_result_order::{reorder_tool_result_blocks, AnthropicCalls};
use crate::tools::{anthropic_tools_to_openai, openai_tools_to_anthropic, OpenAiToolEmitOptions};
use router_core::{lookup_model_spec, ModelSpec};
use serde_json::{json, Value};

const TOOL_RESULT_ERROR_MARKER: &str = "[tool error]";

/// Options controlling Anthropic → OpenAI request emission.
#[derive(Debug, Clone, Default)]
pub struct AnthropicToOpenAiOptions {
    pub target_model: Option<String>,
    pub strict_tools: bool,
}

/// Options controlling OpenAI → Anthropic request emission.
#[derive(Debug, Clone, Default)]
pub struct OpenAiToAnthropicOptions {
    pub target_model: Option<String>,
    /// Optional pre-resolved quirks; when `None`, looked up from `target_model`.
    pub capabilities: Option<ModelSpec>,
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

/// Translate OpenAI Chat Completions request → Anthropic Messages request.
pub fn openai_to_anthropic_request(
    req: &OpenAiChatRequest,
    opts: &OpenAiToAnthropicOptions,
) -> Result<AnthropicMessagesRequest, TranslateError> {
    let mut system_blocks: Vec<AnthropicContentBlock> = Vec::new();
    let mut messages: Vec<AnthropicMessage> = Vec::new();
    let mut pending_tool_results: Vec<AnthropicContentBlock> = Vec::new();
    let mut leading = true;

    let flush_tool_results = |pending: &mut Vec<AnthropicContentBlock>,
                              out: &mut Vec<AnthropicMessage>| {
        if pending.is_empty() {
            return;
        }
        out.push(AnthropicMessage {
            role: "user".into(),
            content: AnthropicMessageContent::Blocks(std::mem::take(pending)),
        });
    };

    for msg in &req.messages {
        match msg.role.as_str() {
            "system" | "developer" => {
                if leading {
                    for text in openai_system_texts(msg) {
                        system_blocks.push(AnthropicContentBlock::Text { text });
                    }
                } else {
                    flush_tool_results(&mut pending_tool_results, &mut messages);
                    messages.push(AnthropicMessage {
                        role: "user".into(),
                        content: AnthropicMessageContent::Blocks(
                            openai_system_texts(msg)
                                .into_iter()
                                .map(|text| AnthropicContentBlock::Text { text })
                                .collect(),
                        ),
                    });
                }
            }
            "tool" => {
                leading = false;
                pending_tool_results.push(build_tool_result_block(msg)?);
            }
            "assistant" => {
                leading = false;
                flush_tool_results(&mut pending_tool_results, &mut messages);
                messages.push(build_anthropic_assistant(msg)?);
            }
            _ => {
                leading = false;
                flush_tool_results(&mut pending_tool_results, &mut messages);
                messages.push(build_anthropic_user(msg)?);
            }
        }
    }
    flush_tool_results(&mut pending_tool_results, &mut messages);

    let system = if system_blocks.is_empty() {
        None
    } else if system_blocks.len() == 1 {
        match &system_blocks[0] {
            AnthropicContentBlock::Text { text } => Some(AnthropicSystem::Text(text.clone())),
            _ => Some(AnthropicSystem::Blocks(system_blocks)),
        }
    } else {
        Some(AnthropicSystem::Blocks(system_blocks))
    };

    let tools = req.tools.as_ref().map(|t| openai_tools_to_anthropic(t));
    let tool_choice = req
        .tool_choice
        .as_ref()
        .and_then(openai_to_anthropic_tool_choice);

    let max_tokens = req.max_tokens.or(req.max_completion_tokens);
    let stop_sequences = req.stop.as_ref().map(|s| match s {
        OpenAiStop::One(v) => vec![v.clone()],
        OpenAiStop::Many(v) => v.clone(),
    });

    let mut out = AnthropicMessagesRequest {
        model: opts.target_model.clone().or_else(|| req.model.clone()),
        system,
        messages,
        tools,
        tool_choice,
        max_tokens,
        temperature: req.temperature,
        top_p: req.top_p,
        top_k: None,
        stop_sequences,
        stream: req.stream,
    };

    let capabilities = opts.capabilities.clone().unwrap_or_else(|| {
        out.model
            .as_deref()
            .map(lookup_model_spec)
            .unwrap_or_default()
    });
    apply_anthropic_sampling(&mut out, &capabilities);

    Ok(out)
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

fn openai_system_texts(msg: &OpenAiChatMessage) -> Vec<String> {
    match &msg.content {
        Some(OpenAiMessageContent::Text(t)) if !t.is_empty() => vec![t.clone()],
        Some(OpenAiMessageContent::Parts(parts)) => parts
            .iter()
            .filter_map(|p| match p {
                OpenAiContentPart::Text { text } if !text.is_empty() => Some(text.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn build_tool_result_block(
    msg: &OpenAiChatMessage,
) -> Result<AnthropicContentBlock, TranslateError> {
    let tool_use_id = msg
        .tool_call_id
        .clone()
        .ok_or_else(|| TranslateError::MissingField("tool_call_id".into()))?;
    let content = match &msg.content {
        None => Some(ToolResultContent::Text(String::new())),
        Some(OpenAiMessageContent::Text(t)) => Some(ToolResultContent::Text(t.clone())),
        Some(OpenAiMessageContent::Parts(parts)) => {
            let blocks: Vec<AnthropicContentBlock> = parts
                .iter()
                .map(|p| match p {
                    OpenAiContentPart::Text { text } => {
                        AnthropicContentBlock::Text { text: text.clone() }
                    }
                    OpenAiContentPart::ImageUrl { image_url } => AnthropicContentBlock::Image {
                        source: parse_data_url(&image_url.url),
                    },
                })
                .collect();
            if blocks.is_empty() {
                Some(ToolResultContent::Text(String::new()))
            } else {
                Some(ToolResultContent::Blocks(blocks))
            }
        }
    };
    Ok(AnthropicContentBlock::ToolResult {
        tool_use_id,
        content,
        is_error: None,
    })
}

fn build_anthropic_assistant(msg: &OpenAiChatMessage) -> Result<AnthropicMessage, TranslateError> {
    let tool_calls = msg.tool_calls.as_deref().unwrap_or(&[]);
    if tool_calls.is_empty() {
        let content = match &msg.content {
            Some(OpenAiMessageContent::Text(t)) => AnthropicMessageContent::Text(t.clone()),
            Some(OpenAiMessageContent::Parts(parts)) => {
                AnthropicMessageContent::Blocks(openai_parts_to_anthropic_blocks(parts))
            }
            None => AnthropicMessageContent::Text(String::new()),
        };
        return Ok(AnthropicMessage {
            role: "assistant".into(),
            content,
        });
    }

    let mut blocks = Vec::new();
    if let Some(content) = &msg.content {
        let text = content.as_text();
        if !text.is_empty() {
            blocks.push(AnthropicContentBlock::Text { text });
        }
    }
    for tc in tool_calls {
        let input = parse_tool_arguments(&tc.function.arguments);
        blocks.push(AnthropicContentBlock::ToolUse {
            id: tc.id.clone(),
            name: tc.function.name.clone(),
            input,
        });
    }
    Ok(AnthropicMessage {
        role: "assistant".into(),
        content: AnthropicMessageContent::Blocks(blocks),
    })
}

fn build_anthropic_user(msg: &OpenAiChatMessage) -> Result<AnthropicMessage, TranslateError> {
    let content = match &msg.content {
        Some(OpenAiMessageContent::Text(t)) => {
            AnthropicMessageContent::Blocks(vec![AnthropicContentBlock::Text { text: t.clone() }])
        }
        Some(OpenAiMessageContent::Parts(parts)) => {
            AnthropicMessageContent::Blocks(openai_parts_to_anthropic_blocks(parts))
        }
        None => AnthropicMessageContent::Blocks(vec![AnthropicContentBlock::Text {
            text: String::new(),
        }]),
    };
    Ok(AnthropicMessage {
        role: "user".into(),
        content,
    })
}

fn openai_parts_to_anthropic_blocks(parts: &[OpenAiContentPart]) -> Vec<AnthropicContentBlock> {
    parts
        .iter()
        .map(|p| match p {
            OpenAiContentPart::Text { text } => AnthropicContentBlock::Text { text: text.clone() },
            OpenAiContentPart::ImageUrl { image_url } => AnthropicContentBlock::Image {
                source: parse_data_url(&image_url.url),
            },
        })
        .collect()
}

fn parse_data_url(url: &str) -> AnthropicImageSource {
    if let Some(rest) = url.strip_prefix("data:") {
        if let Some((mime, data)) = rest.split_once(";base64,") {
            if !data.is_empty() {
                return AnthropicImageSource::Base64 {
                    media_type: mime.to_string(),
                    data: data.to_string(),
                };
            }
        }
    }
    AnthropicImageSource::Url {
        url: url.to_string(),
    }
}

fn parse_tool_arguments(raw: &str) -> Value {
    if raw.is_empty() {
        return json!({});
    }
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(map)) => Value::Object(map),
        Ok(_) | Err(_) => json!({}),
    }
}

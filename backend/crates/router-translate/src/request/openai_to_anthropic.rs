use crate::anthropic::{
    AnthropicContentBlock, AnthropicImageSource, AnthropicMessage, AnthropicMessageContent,
    AnthropicMessagesRequest, AnthropicSystem, ToolResultContent,
};
use crate::anthropic_sampling::apply_anthropic_sampling;
use crate::error::TranslateError;
use crate::openai::{
    OpenAiChatMessage, OpenAiChatRequest, OpenAiContentPart, OpenAiMessageContent, OpenAiStop,
};
use crate::tool_choice::openai_to_anthropic_tool_choice;
use crate::tools::openai_tools_to_anthropic;
use router_core::{lookup_model_spec, ModelSpec};
use serde_json::{json, Value};

/// Options controlling OpenAI → Anthropic request emission.
#[derive(Debug, Clone, Default)]
pub struct OpenAiToAnthropicOptions {
    pub target_model: Option<String>,
    /// Optional pre-resolved quirks; when `None`, looked up from `target_model`.
    pub capabilities: Option<ModelSpec>,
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

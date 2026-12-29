use crate::anthropic::AnthropicUsage;
use crate::error::TranslateError;
use crate::openai_stream_error::{openai_chat_stream_failure, OpenAiStreamFailure};
use crate::openai::{
    OpenAiChatChunk, OpenAiChunkChoice, OpenAiDelta, OpenAiToolCallDelta,
    OpenAiToolCallFunctionDelta, OpenAiUsage,
};
use crate::response::{
    map_anthropic_stop_reason, openai_finish_to_anthropic_stop_reason, reconciled_chat_tool_finish,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Anthropic SSE event envelope (parsed JSON body after `data:`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AnthropicStreamEvent {
    MessageStart {
        message: AnthropicStreamMessage,
    },
    ContentBlockStart {
        index: u32,
        content_block: Value,
    },
    ContentBlockDelta {
        index: u32,
        delta: AnthropicStreamDelta,
    },
    ContentBlockStop {
        index: u32,
    },
    MessageDelta {
        delta: AnthropicMessageDelta,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<AnthropicUsage>,
    },
    MessageStop,
}

/// Message payload inside `message_start`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct AnthropicStreamMessage {
    #[serde(default)]
    pub id: String,
    #[serde(default, rename = "type")]
    pub message_type: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub content: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_sequence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<AnthropicUsage>,
}

/// Content-block delta payload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AnthropicStreamDelta {
    TextDelta { text: String },
    InputJsonDelta { partial_json: String },
    ThinkingDelta { thinking: String },
}

/// Message-level delta (`stop_reason`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct AnthropicMessageDelta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_sequence: Option<String>,
}

/// Mutable state for Anthropic → OpenAI stream translation.
#[derive(Debug, Clone, Default)]
pub struct AnthropicToOpenAiStreamState {
    pub message_id: String,
    pub model: String,
    pub created: i64,
    pub tool_idx: u32,
    current_tool: bool,
    current_tool_source: u32,
    current_tool_id: String,
    current_tool_name: String,
    current_tool_args: String,
}

/// Mutable state for OpenAI → Anthropic stream translation.
#[derive(Debug, Clone, Default)]
pub struct OpenAiToAnthropicStreamState {
    pub message_id: String,
    pub model: String,
    pub started: bool,
    pub block_idx: u32,
    text_open: bool,
    thinking_open: bool,
    tool_blocks: Vec<OpenToolBlock>,
    pub tool_use_emitted: bool,
    pub finish_reason: Option<String>,
    estimated_input_tokens: u64,
    /// True after assistant content (text/thinking/tool) was forwarded.
    pub output_started: bool,
}

#[derive(Debug, Clone, Default)]
struct OpenToolBlock {
    index: u32,
    openai_index: u32,
    id: String,
    name: String,
    args: String,
    started: bool,
}

/// Convert one Anthropic SSE event into zero or more OpenAI chat chunks.
pub fn anthropic_event_to_openai_chunks(
    state: &mut AnthropicToOpenAiStreamState,
    event: &AnthropicStreamEvent,
) -> Result<Vec<OpenAiChatChunk>, TranslateError> {
    match event {
        AnthropicStreamEvent::MessageStart { message } => {
            if !message.id.is_empty() {
                state.message_id = message.id.clone();
            }
            if state.model.is_empty() && !message.model.is_empty() {
                state.model = message.model.clone();
            }
            let usage = message.usage.as_ref().map(openai_usage_from_anthropic);
            Ok(vec![chunk(
                state,
                OpenAiDelta {
                    role: Some("assistant".into()),
                    content: Some(String::new()),
                    ..Default::default()
                },
                None,
                usage,
            )])
        }
        AnthropicStreamEvent::ContentBlockStart {
            index,
            content_block,
        } => {
            let block_type = content_block
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            state.current_tool = block_type == "tool_use";
            if !state.current_tool {
                return Ok(vec![]);
            }
            state.current_tool_source = *index;
            state.current_tool_id = content_block
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            state.current_tool_name = content_block
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            state.current_tool_args.clear();
            if state.current_tool_name.is_empty() {
                return Ok(vec![]);
            }
            Ok(vec![chunk(
                state,
                OpenAiDelta {
                    tool_calls: Some(vec![OpenAiToolCallDelta {
                        index: Some(state.tool_idx),
                        id: Some(state.current_tool_id.clone()),
                        call_type: Some("function".into()),
                        function: Some(OpenAiToolCallFunctionDelta {
                            name: Some(state.current_tool_name.clone()),
                            arguments: Some(String::new()),
                        }),
                    }]),
                    ..Default::default()
                },
                None,
                None,
            )])
        }
        AnthropicStreamEvent::ContentBlockDelta { delta, .. } => match delta {
            AnthropicStreamDelta::TextDelta { text } => Ok(vec![chunk(
                state,
                OpenAiDelta {
                    content: Some(text.clone()),
                    ..Default::default()
                },
                None,
                None,
            )]),
            AnthropicStreamDelta::ThinkingDelta { thinking } => {
                if thinking.is_empty() {
                    return Ok(vec![]);
                }
                Ok(vec![chunk(
                    state,
                    OpenAiDelta {
                        reasoning_content: Some(thinking.clone()),
                        ..Default::default()
                    },
                    None,
                    None,
                )])
            }
            AnthropicStreamDelta::InputJsonDelta { partial_json } => {
                if state.current_tool {
                    state.current_tool_args.push_str(partial_json);
                }
                Ok(vec![])
            }
        },
        AnthropicStreamEvent::ContentBlockStop { .. } => {
            if !state.current_tool {
                return Ok(vec![]);
            }
            state.current_tool = false;
            let args = if state.current_tool_args.is_empty() {
                "{}".to_string()
            } else {
                state.current_tool_args.clone()
            };
            let out = chunk(
                state,
                OpenAiDelta {
                    tool_calls: Some(vec![OpenAiToolCallDelta {
                        index: Some(state.tool_idx),
                        id: None,
                        call_type: None,
                        function: Some(OpenAiToolCallFunctionDelta {
                            name: None,
                            arguments: Some(args),
                        }),
                    }]),
                    ..Default::default()
                },
                None,
                None,
            );
            state.tool_idx += 1;
            Ok(vec![out])
        }
        AnthropicStreamEvent::MessageDelta { delta, usage } => {
            let finish = reconciled_chat_tool_finish(
                map_anthropic_stop_reason(delta.stop_reason.as_deref()),
                state.tool_idx as usize,
            );
            Ok(vec![chunk(
                state,
                OpenAiDelta::default(),
                Some(finish),
                usage.as_ref().map(openai_usage_from_anthropic),
            )])
        }
        AnthropicStreamEvent::MessageStop => Ok(vec![]),
    }
}

/// Result of translating one OpenAI stream chunk.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenAiAnthropicChunkResult {
    pub events: Vec<AnthropicStreamEvent>,
    pub stream_failure: Option<OpenAiStreamFailure>,
}

/// Convert one OpenAI chat.completion.chunk into Anthropic SSE events.
pub fn openai_chunk_to_anthropic_events(
    state: &mut OpenAiToAnthropicStreamState,
    chunk_in: &OpenAiChatChunk,
) -> Result<OpenAiAnthropicChunkResult, TranslateError> {
    if !chunk_in.id.is_empty() {
        state.message_id = chunk_in.id.clone();
    }
    if state.model.is_empty() && !chunk_in.model.is_empty() {
        state.model = chunk_in.model.clone();
    }
    if let Some(usage) = &chunk_in.usage {
        if usage.prompt_tokens > 0 {
            state.estimated_input_tokens = usage.prompt_tokens;
        }
    }

    let chunk_value = serde_json::to_value(chunk_in).unwrap_or(Value::Null);
    if let Some(failure) = openai_chat_stream_failure(&chunk_value) {
        if !state.started && !state.output_started {
            return Err(TranslateError::open_ai_stream_failure(failure));
        }
        return Ok(OpenAiAnthropicChunkResult {
            events: Vec::new(),
            stream_failure: Some(failure),
        });
    }

    let mut events = Vec::new();
    if !state.started {
        state.started = true;
        events.push(AnthropicStreamEvent::MessageStart {
            message: AnthropicStreamMessage {
                id: if state.message_id.is_empty() {
                    "msg_translated".into()
                } else {
                    state.message_id.clone()
                },
                message_type: "message".into(),
                role: "assistant".into(),
                model: state.model.clone(),
                content: vec![],
                stop_reason: None,
                stop_sequence: None,
                usage: Some(AnthropicUsage {
                    input_tokens: state.estimated_input_tokens,
                    output_tokens: 0,
                    ..Default::default()
                }),
            },
        });
    }

    let Some(choice) = chunk_in.choices.first() else {
        return Ok(OpenAiAnthropicChunkResult {
            events,
            stream_failure: None,
        });
    };
    let delta = &choice.delta;

    if let Some(reasoning) = &delta.reasoning_content {
        if !reasoning.is_empty() {
            if !state.thinking_open {
                close_text_if_open(state, &mut events);
                events.push(AnthropicStreamEvent::ContentBlockStart {
                    index: state.block_idx,
                    content_block: json!({ "type": "thinking", "thinking": "" }),
                });
                state.thinking_open = true;
                state.block_idx += 1;
            }
            events.push(AnthropicStreamEvent::ContentBlockDelta {
                index: state.block_idx - 1,
                delta: AnthropicStreamDelta::ThinkingDelta {
                    thinking: reasoning.clone(),
                },
            });
            mark_output_started(state);
        }
    }

    if let Some(content) = &delta.content {
        if !content.is_empty() {
            if !state.text_open {
                close_thinking_if_open(state, &mut events);
                events.push(AnthropicStreamEvent::ContentBlockStart {
                    index: state.block_idx,
                    content_block: json!({ "type": "text", "text": "" }),
                });
                state.text_open = true;
                state.block_idx += 1;
            }
            events.push(AnthropicStreamEvent::ContentBlockDelta {
                index: state.block_idx - 1,
                delta: AnthropicStreamDelta::TextDelta {
                    text: content.clone(),
                },
            });
            mark_output_started(state);
        }
    }

    if let Some(tool_calls) = &delta.tool_calls {
        close_text_if_open(state, &mut events);
        close_thinking_if_open(state, &mut events);
        for tc in tool_calls {
            emit_tool_call_delta(state, tc, &mut events);
        }
    }

    if let Some(finish) = &choice.finish_reason {
        state.finish_reason = Some(finish.clone());
        close_text_if_open(state, &mut events);
        close_thinking_if_open(state, &mut events);
        flush_open_tools(state, &mut events);

        let mut stop = openai_finish_to_anthropic_stop_reason(finish);
        if state.tool_use_emitted {
            stop = "tool_use".into();
        } else if stop == "tool_use" {
            stop = "end_turn".into();
        }
        let usage = chunk_in.usage.as_ref().map(|u| AnthropicUsage {
            input_tokens: u.prompt_tokens,
            output_tokens: u.completion_tokens,
            ..Default::default()
        });
        events.push(AnthropicStreamEvent::MessageDelta {
            delta: AnthropicMessageDelta {
                stop_reason: Some(stop),
                stop_sequence: None,
            },
            usage,
        });
        events.push(AnthropicStreamEvent::MessageStop);
    }

    Ok(OpenAiAnthropicChunkResult {
        events,
        stream_failure: None,
    })
}

fn mark_output_started(state: &mut OpenAiToAnthropicStreamState) {
    state.output_started = true;
}

fn emit_tool_call_delta(
    state: &mut OpenAiToAnthropicStreamState,
    tc: &OpenAiToolCallDelta,
    events: &mut Vec<AnthropicStreamEvent>,
) {
    let openai_index = tc.index.unwrap_or(0);
    let slot = if let Some(pos) = state
        .tool_blocks
        .iter()
        .position(|b| b.openai_index == openai_index)
    {
        pos
    } else {
        let pos = state.tool_blocks.len();
        state.tool_blocks.push(OpenToolBlock {
            index: state.block_idx,
            openai_index,
            ..Default::default()
        });
        state.block_idx += 1;
        pos
    };

    if let Some(id) = &tc.id {
        state.tool_blocks[slot].id = id.clone();
    }
    if let Some(function) = &tc.function {
        if let Some(name) = &function.name {
            state.tool_blocks[slot].name = name.clone();
        }
        if let Some(args) = &function.arguments {
            state.tool_blocks[slot].args.push_str(args);
        }
    }

    if !state.tool_blocks[slot].started && !state.tool_blocks[slot].name.is_empty() {
        let block = &state.tool_blocks[slot];
        events.push(AnthropicStreamEvent::ContentBlockStart {
            index: block.index,
            content_block: json!({
                "type": "tool_use",
                "id": block.id,
                "name": block.name,
                "input": {}
            }),
        });
        state.tool_blocks[slot].started = true;
        state.tool_use_emitted = true;
        mark_output_started(state);
    }

    if let Some(function) = &tc.function {
        if let Some(args) = &function.arguments {
            if !args.is_empty() && state.tool_blocks[slot].started {
                let index = state.tool_blocks[slot].index;
                events.push(AnthropicStreamEvent::ContentBlockDelta {
                    index,
                    delta: AnthropicStreamDelta::InputJsonDelta {
                        partial_json: args.clone(),
                    },
                });
            }
        }
    }
}

fn flush_open_tools(
    state: &mut OpenAiToAnthropicStreamState,
    events: &mut Vec<AnthropicStreamEvent>,
) {
    for block in &state.tool_blocks {
        if block.started {
            events.push(AnthropicStreamEvent::ContentBlockStop { index: block.index });
        }
    }
    state.tool_blocks.clear();
}

fn close_text_if_open(
    state: &mut OpenAiToAnthropicStreamState,
    events: &mut Vec<AnthropicStreamEvent>,
) {
    if state.text_open {
        events.push(AnthropicStreamEvent::ContentBlockStop {
            index: state.block_idx - 1,
        });
        state.text_open = false;
    }
}

fn close_thinking_if_open(
    state: &mut OpenAiToAnthropicStreamState,
    events: &mut Vec<AnthropicStreamEvent>,
) {
    if state.thinking_open {
        events.push(AnthropicStreamEvent::ContentBlockStop {
            index: state.block_idx - 1,
        });
        state.thinking_open = false;
    }
}

fn chunk(
    state: &AnthropicToOpenAiStreamState,
    delta: OpenAiDelta,
    finish_reason: Option<String>,
    usage: Option<OpenAiUsage>,
) -> OpenAiChatChunk {
    OpenAiChatChunk {
        id: state.message_id.clone(),
        object: "chat.completion.chunk".into(),
        created: Some(state.created),
        model: state.model.clone(),
        choices: vec![OpenAiChunkChoice {
            index: 0,
            delta,
            finish_reason,
        }],
        usage,
        error: None,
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

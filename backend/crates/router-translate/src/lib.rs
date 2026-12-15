//! Protocol translation between Anthropic Messages and OpenAI Chat Completions.
//!
//! Pure Rust MVP covering request, response, tool-schema strictify, and
//! streaming delta helpers needed for smoke tool schemas.

pub mod anthropic;
pub mod anthropic_sampling;
pub mod error;
mod json_span;
pub mod message_strip;
pub mod notice;
pub mod openai;
pub mod request;
pub mod response;
pub mod stream;
pub mod strictify;
pub mod tool_choice;
pub mod tools;
pub mod tools_cache;

pub use anthropic::{
    AnthropicContentBlock, AnthropicMessage, AnthropicMessageContent, AnthropicMessagesRequest,
    AnthropicMessagesResponse, AnthropicSystem, AnthropicUsage, ToolResultContent,
};
pub use anthropic_sampling::{
    apply_anthropic_sampling, apply_anthropic_sampling_for_model, rejected_sampling_params,
    ANTHROPIC_SAMPLING_PARAMS,
};
pub use error::TranslateError;
pub use message_strip::{
    strip_feedback_footer_from_gemini_contents, strip_feedback_footer_from_messages,
    strip_routing_marker_from_gemini_contents, strip_routing_marker_from_messages,
};
pub use openai::{
    OpenAiChatChunk, OpenAiChatMessage, OpenAiChatRequest, OpenAiChatResponse, OpenAiChoice,
    OpenAiChunkChoice, OpenAiDelta, OpenAiMessageContent, OpenAiToolCall, OpenAiUsage,
};
pub use request::{
    anthropic_to_openai_request, openai_to_anthropic_request, AnthropicToOpenAiOptions,
    OpenAiToAnthropicOptions,
};
pub use response::{
    anthropic_to_openai_response, map_anthropic_stop_reason,
    openai_finish_to_anthropic_stop_reason, openai_to_anthropic_response,
    reconciled_chat_tool_finish,
};
pub use stream::{
    anthropic_event_to_openai_chunks, openai_chunk_to_anthropic_events, AnthropicStreamDelta,
    AnthropicStreamEvent, AnthropicToOpenAiStreamState, OpenAiToAnthropicStreamState,
};
pub use strictify::{close_openai_schema_objects, strictify_openai_schema};
pub use tool_choice::{
    anthropic_to_openai_tool_choice, openai_to_anthropic_tool_choice, parse_anthropic_tool_choice,
    parse_openai_tool_choice, ToolChoiceKind,
};
pub use tools::{
    anthropic_tools_to_openai, openai_tools_to_anthropic, AnthropicTool, OpenAiFunction,
    OpenAiTool, OpenAiToolEmitOptions,
};
pub use tools_cache::{
    cached_tools_fragment, targets as tools_cache_targets, MAX_CACHED_TOOLS_FRAGMENT_BYTES,
    TRANSLATED_TOOLS_CACHE_SIZE,
};

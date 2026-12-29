//! Protocol translation between Anthropic Messages, OpenAI Chat Completions,
//! and Gemini generateContent shapes.
//!
//! Pure Rust MVP covering request, response, tool-schema strictify,
//! streaming delta helpers, and Gemini→OpenAI (including model-role
//! `functionResponse` preservation).
//!
//! Also hosts Responses `input` cleanup helpers (routing-badge / feedback-footer
//! single-pass byte splicing; upstream `78f35082a801`) and Anthropic user-prompt
//! text extraction that keeps instructions trailing a leading client wrapper
//! (upstream `dbea689221d4`).
//!
//! Ingress JSON hardening + `$ref` expansion budgets: upstream `91ca3231ecfd`.

pub mod anthropic;
pub mod anthropic_images;
pub mod anthropic_sampling;
pub mod claude_route;
pub mod client_injected;
pub mod custom_tool_input;
pub mod empty_completion;
pub mod error;
pub mod gemini;
pub mod json_object;
mod json_span;
pub mod media_requirements;
pub mod message_strip;
pub mod native_responses;
pub mod notice;
pub mod openai;
pub mod openai_stream_error;
pub mod reasoning;
pub mod request;
pub mod response;
pub mod responses_badge_strip;
pub mod responses_previous_response;
pub mod responses_writer;
pub mod schema_inline;
pub mod stream;
pub mod strictify;
pub mod tool_choice;
pub mod tool_result_order;
pub mod tools;
pub mod tools_cache;
pub mod user_prompt_text;

pub use anthropic::{
    AnthropicContentBlock, AnthropicMessage, AnthropicMessageContent, AnthropicMessagesRequest,
    AnthropicMessagesResponse, AnthropicSystem, AnthropicUsage, ToolResultContent,
};
pub use anthropic_images::{
    build_anthropic_image_block, fit_anthropic_images, fit_anthropic_images_for_provider,
    fit_anthropic_request_images, MAX_REQUEST_BODY_BYTES,
};
pub use anthropic_sampling::{
    apply_anthropic_sampling, apply_anthropic_sampling_for_model, rejected_sampling_params,
    ANTHROPIC_SAMPLING_PARAMS,
};
pub use claude_route::{
    claude_code_route_structural_body, MIN_ROUTE_SCAN_BYTES, MIN_TOOL_PAYLOAD_BYTES,
};
pub use client_injected::{is_claude_code_injected_block, without_leading_client_injected_text};
pub use custom_tool_input::{
    custom_tool_input, truncation_aware_custom_tool_input, CustomToolArgumentsError,
    ToolCallTruncatedError, TruncationAwareError,
};
pub use empty_completion::{
    apply_responses_completion_status, chat_completion_has_usable_output,
    chat_message_has_usable_output, classify_buffered_chat_completion,
    openai_chat_finish_is_length, openai_chat_has_usable_output,
    openai_chat_responses_incomplete_reason, openai_chat_settles_responses,
    responses_has_output_or_cap, validate_buffered_translated_completion, BufferedChatCompletion,
    BufferedFinalizeError, BufferedTranslatedCompletion, EmptyCompletionError,
    CHAT_FINISH_FILTERED, CHAT_FINISH_LENGTH, UPSTREAM_EMPTY_COMPLETION_CAUSE,
    UPSTREAM_EMPTY_COMPLETION_MESSAGE, UPSTREAM_EMPTY_COMPLETION_TYPE,
};
pub use error::TranslateError;
pub use gemini::{
    classify_last_message_gemini, escalation_gemini_message_role, gemini_conversation_messages,
    gemini_ends_with_user_prompt, gemini_escalation_role_for_content, gemini_last_kind,
    gemini_last_user_message, gemini_routing_prompt_facts, gemini_system_text,
    gemini_to_openai_chat, gemini_to_openai_chat_body, gemini_tool_result_turn,
    ConversationMessage, ConversationToolCall, ConversationToolResult, EscalationRole,
    GeminiLastKind, GeminiLastUserMessageInfo, GeminiRoutingPromptFacts, ERR_GEMINI_CACHED_CONTENT,
};
pub use json_object::{
    count_top_level_key, json_nesting_depth_exceeded, validate_json_object, NotJsonObjectError,
    MAX_JSON_NESTING_DEPTH,
};
pub use media_requirements::{openai_media_requirements, MAX_OPENAI_MEDIA_DEPTH};
pub use message_strip::{
    strip_feedback_footer_from_gemini_contents, strip_feedback_footer_from_messages,
    strip_routing_marker_from_gemini_contents, strip_routing_marker_from_messages,
};
pub use native_responses::{
    effective_native_http_status, native_responses_has_usable_output,
    native_responses_is_empty_terminal, responses_body_has_conversation_ref,
    responses_bytes_have_conversation_ref, validate_buffered_native_completion,
    validate_native_responses_event, NativeResponsesStatus, ResponsesEventType,
};
pub use notice::{
    FIRST_ROUTED_PROMPT_CONFIRMATION, FIRST_ROUTED_PROMPT_END_CONFIRMATION, RESCUE_DETAIL_PREFIX,
    ROUTER_NOTICE_SENTINEL, SLOW_START_PREFIX,
};
pub use openai::{
    OpenAiChatChunk, OpenAiChatMessage, OpenAiChatRequest, OpenAiChatResponse, OpenAiChoice,
    OpenAiChunkChoice, OpenAiDelta, OpenAiMessageContent, OpenAiToolCall, OpenAiUsage,
};
pub use openai_stream_error::{
    anthropic_error_type_for_status, anthropic_sse_error_data, openai_chat_stream_failure,
    openai_stream_error_status, OpenAiStreamFailure, OPENAI_CHAT_STREAM_FAILURE_MESSAGE,
};
pub use reasoning::{
    apply_reasoning_intent, nearest_reasoning_level, parse_reasoning_effort,
    parse_reasoning_intent, ReasoningIncompatible, ReasoningIntent, ReasoningIntentKind,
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
pub use responses_badge_strip::{
    strip_feedback_footer_from_responses_input, strip_routing_badge_from_responses_input,
    TranslateStripError,
};
pub use responses_previous_response::{
    previous_response_id_requires_native, responses_body_has_previous_response_id,
    responses_bytes_have_previous_response_id, RESPONSES_PREVIOUS_RESPONSE_NATIVE_ONLY,
};
pub use responses_writer::{NoticeCapabilities, ResponsesNoticeState, ResponsesWriterState};
pub use schema_inline::{
    inline_schema_defs, inline_schema_defs_with_budget, sanitize_schema_for_gemini,
    sanitize_schema_for_gemini_with_budget, schema_contains_definitions_or_refs, GeminiSchemaError,
    GeminiSchemaIncompatible, SchemaInlineBudget, SchemaInlineBudgetExceeded,
};
pub use stream::{
    anthropic_event_to_openai_chunks, openai_chunk_to_anthropic_events, AnthropicStreamDelta,
    AnthropicStreamEvent, AnthropicToOpenAiStreamState, OpenAiAnthropicChunkResult,
    OpenAiToAnthropicStreamState,
};
pub use strictify::{close_openai_schema_objects, strictify_openai_schema};
pub use tool_choice::{
    anthropic_to_openai_tool_choice, openai_to_anthropic_tool_choice, parse_anthropic_tool_choice,
    parse_openai_tool_choice, ToolChoiceKind,
};
pub use tool_result_order::{
    positioned_tool_results, reorder_tool_result_blocks, AnthropicCall, AnthropicCalls,
};
pub use tools::{
    anthropic_tools_to_openai, openai_tools_to_anthropic, AnthropicTool, OpenAiFunction,
    OpenAiTool, OpenAiToolEmitOptions,
};
pub use tools_cache::{
    cached_tools_fragment, targets as tools_cache_targets, MAX_CACHED_TOOLS_FRAGMENT_BYTES,
    TRANSLATED_TOOLS_CACHE_SIZE,
};
pub use user_prompt_text::{
    anthropic_only_user_message_text, user_prompt_text_with_policy, ClientWrapperPolicy,
};

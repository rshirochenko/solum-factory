//! SSE parse, relay, keepalive, and OpenAI ↔ Anthropic streaming translators.
//!
//! Request-side tool schema translation (including the shared translated-tools
//! LRU from upstream #3263) lives in `router-translate` and is reused across
//! streamed turns that share the same tools block.
//!
//! Conversation / session-id helpers (`request_context`) mirror upstream
//! `internal/requestcontext`, including UTF-8-safe clipping of legacy raw ids.

pub mod error;
pub mod forward;
pub mod parse;
pub mod request_context;
pub mod responses_prelude;
pub mod sse_machine;
pub mod translate;

pub use error::SseError;
pub use forward::{
    map_upstream_stream, next_with_idle, passthrough_with_idle, passthrough_with_persist,
    with_idle_timeout, PassthroughForwarder, StreamEndReason, StreamTelemetry, StreamUsage,
    DEFAULT_SSE_IDLE_TIMEOUT,
};
pub use parse::{
    encode_comment, encode_data_value, encode_done, encode_frame, missing_tail_delimiter,
    parse_event, parse_event_with_multiline_data, parse_json_event, replace_json_data,
    split_next_event, sse_field_value, starts_json_body, ParsedSseEvent, SseFrame, SseParser,
};
pub use request_context::{
    body_session_id, clip_legacy_raw_session_id, metadata_session_id, ConversationSurface,
    LEGACY_RAW_SESSION_ID_LIMIT,
};
pub use responses_prelude::{
    enable_native_conversation_completion_preserve,
    enable_native_conversation_completion_preserve_bytes, prepare_responses_target_notice,
    ResponsesPreludeBuffer, ResponsesTargetNoticeAction,
};
pub use sse_machine::{ClientState, SseEndReason, SseLifecycleMachine, UpstreamState};
pub use translate::{AnthropicToOpenAiSse, OpenAiToAnthropicSse};

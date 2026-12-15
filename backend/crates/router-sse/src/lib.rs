//! SSE parse, relay, keepalive, and OpenAI ↔ Anthropic streaming translators.
//!
//! Request-side tool schema translation (including the shared translated-tools
//! LRU from upstream #3263) lives in `router-translate` and is reused across
//! streamed turns that share the same tools block.

pub mod error;
pub mod forward;
pub mod parse;
pub mod sse_machine;
pub mod translate;

pub use error::SseError;
pub use forward::{
    map_upstream_stream, next_with_idle, passthrough_with_idle, passthrough_with_persist,
    with_idle_timeout, PassthroughForwarder, StreamEndReason, StreamTelemetry, StreamUsage,
    DEFAULT_SSE_IDLE_TIMEOUT,
};
pub use parse::{encode_comment, encode_done, encode_frame, sse_field_value, SseFrame, SseParser};
pub use sse_machine::{ClientState, SseEndReason, SseLifecycleMachine, UpstreamState};
pub use translate::{AnthropicToOpenAiSse, OpenAiToAnthropicSse};

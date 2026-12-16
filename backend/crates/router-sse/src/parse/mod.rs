//! Chunk-boundary-safe SSE frame parser.
//!
//! Also exposes Go-parity helpers:
//! - [`parse_event`] — first `data:` line only (legacy / single-line callers)
//! - [`parse_event_with_multiline_data`] — join all `data:` / bare `data` fields
//! - [`parse_json_event`] — multiline join + ASCII TrimSpace (upstream
//!   `ParseJSONEvent`, #3296) for JSON stream consumers and rewrites
//! - [`encode_data_value`] / [`replace_json_data`] — frame rewritten JSON while
//!   preserving non-data lines (upstream `EncodeDataValue` / `ReplaceJSONData`)

mod encode;
mod event;
mod frame;
mod json_body;
mod rewrite;

#[cfg(kani)]
mod kani_proofs;
#[cfg(test)]
mod tests;

pub use encode::{encode_comment, encode_done, encode_frame};
pub use event::{parse_event, parse_event_with_multiline_data, parse_json_event};
pub use frame::{split_next_event, ParsedSseEvent, SseFrame, SseParser};
pub use json_body::{missing_tail_delimiter, sse_field_value, starts_json_body};
pub use rewrite::{encode_data_value, replace_json_data};

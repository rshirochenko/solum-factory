//! Property tests for Cloudflare Worker helpers (SSE detect + JSON parse).
//!
//! Raise case count with `PROPTEST_CASES` (default 256).

use proptest::prelude::*;
use router_worker::{
    done_frame, keepalive_comment, looks_like_sse, parse_anthropic_messages, parse_openai_chat,
};
use serde_json::{json, Value};

proptest! {
    /// looks_like_sse is true iff the media type (before ';') is text/event-stream.
    #[test]
    fn looks_like_sse_oracle(
        media in prop_oneof![
            Just("text/event-stream".to_string()),
            Just("text/event-stream; charset=utf-8".to_string()),
            Just("TEXT/EVENT-STREAM".to_string()),
            Just("application/json".to_string()),
            Just("text/plain".to_string()),
            ".*",
        ]
    ) {
        let media = if media.len() > 128 { media[..128].to_string() } else { media };
        let expected = media
            .split(';')
            .next()
            .map(str::trim)
            .is_some_and(|ct| ct.eq_ignore_ascii_case("text/event-stream"));
        prop_assert_eq!(looks_like_sse(&media), expected);
    }

    /// keepalive / done helpers always produce non-empty UTF-8 frames.
    #[test]
    fn sse_helpers_nonempty(comment in prop::collection::vec(prop::char::range(' ', '~'), 0..64)
        .prop_map(|c| c.into_iter().collect::<String>()))
    {
        let keep = keepalive_comment(&comment);
        prop_assert!(!keep.is_empty());
        prop_assert!(keep.contains(':'));
        let done = done_frame();
        prop_assert!(done.contains("DONE") || done.contains("data:"));
    }

    /// Arbitrary JSON never panics parse helpers (Result only).
    #[test]
    fn parse_chat_never_panics(body in prop_oneof![
        Just(json!({})),
        Just(json!({"model":"gpt","messages":[]})),
        Just(Value::Null),
        Just(Value::Bool(true)),
        Just(json!([1,2,3])),
        prop::collection::btree_map(".{0,8}", Just(Value::Null), 0..6)
            .prop_map(|m| Value::Object(m.into_iter().collect())),
    ]) {
        let _ = parse_openai_chat(&body);
        let _ = parse_anthropic_messages(&body);
    }
}

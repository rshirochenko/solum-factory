//! Thin helpers that keep `router-sse` on the Worker dependency graph.

use router_sse::{encode_comment, encode_done};

/// Whether an upstream `Content-Type` should be treated as SSE.
pub fn looks_like_sse(content_type: &str) -> bool {
    content_type
        .split(';')
        .next()
        .map(str::trim)
        .is_some_and(|ct| ct.eq_ignore_ascii_case("text/event-stream"))
}

/// Encode a keepalive comment using the shared SSE helpers.
pub fn keepalive_comment(comment: &str) -> String {
    String::from_utf8_lossy(&encode_comment(comment)).into_owned()
}

/// Encode the standard SSE `[DONE]` sentinel (OpenAI-style).
pub fn done_frame() -> String {
    String::from_utf8_lossy(&encode_done()).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_event_stream() {
        assert!(looks_like_sse("text/event-stream"));
        assert!(looks_like_sse("text/event-stream; charset=utf-8"));
        assert!(!looks_like_sse("application/json"));
    }

    #[test]
    fn keepalive_uses_router_sse() {
        let frame = keepalive_comment("ping");
        assert!(frame.contains(":"));
        assert!(done_frame().contains("DONE") || done_frame().contains("data:"));
    }
}

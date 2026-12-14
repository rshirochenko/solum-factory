//! Fuzz Worker OpenAI / Anthropic JSON request parsers.

#![no_main]

use libfuzzer_sys::fuzz_target;
use router_worker::{looks_like_sse, parse_anthropic_messages, parse_openai_chat};

fuzz_target!(|data: &[u8]| {
    if let Ok(ct) = std::str::from_utf8(data) {
        let _ = looks_like_sse(ct);
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(data) else {
        return;
    };
    let _ = parse_openai_chat(&value);
    let _ = parse_anthropic_messages(&value);
});

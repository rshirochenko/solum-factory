//! Fuzz heuristic classifier against arbitrary prompt / metadata.

#![no_main]

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use router_classifier::{classify_features, ClassifyRequest};

#[derive(Debug, Arbitrary)]
struct Input {
    prompt: String,
    message_count: u32,
    tool_count: u32,
    has_images: bool,
}

fuzz_target!(|input: Input| {
    // Bound pathological allocations while still accepting Arbitrary strings.
    let prompt = if input.prompt.len() > 64 * 1024 {
        input.prompt[..64 * 1024].to_string()
    } else {
        input.prompt
    };
    let req = ClassifyRequest {
        prompt,
        message_count: input.message_count,
        tool_count: input.tool_count,
        has_images: input.has_images,
    };
    let facts = classify_features(&req);
    let _ = req.estimated_tokens();
    debug_assert!((0.0..=1.0).contains(&facts.cost_sensitivity));
    debug_assert!((0.0..=1.0).contains(&facts.latency_sensitivity));
    debug_assert!((0.0..=0.95).contains(&facts.confidence));
});

//! Property tests for heuristic classifier invariants.
//!
//! Raise case count with `PROPTEST_CASES` (default 256).

use proptest::prelude::*;
use router_classifier::{classify_features, ClassifyRequest};

const DOMAINS: &[&str] = &["chat", "code", "math", "writing", "research"];

proptest! {
    /// Sensitivities and confidence stay in documented ranges; domain is one of five labels.
    #[test]
    fn classify_bounds(
        prompt in ".*",
        message_count in 0u32..64,
        tool_count in 0u32..32,
        has_images in any::<bool>(),
    ) {
        // Cap prompt size so CI stays fast while still stressing heuristics.
        let prompt = if prompt.len() > 8_192 {
            prompt[..8_192].to_string()
        } else {
            prompt
        };
        let req = ClassifyRequest {
            prompt,
            message_count,
            tool_count,
            has_images,
        };
        let facts = classify_features(&req);
        prop_assert!(DOMAINS.contains(&facts.task_domain.as_str()));
        prop_assert!((0.0..=1.0).contains(&facts.cost_sensitivity));
        prop_assert!((0.0..=1.0).contains(&facts.latency_sensitivity));
        prop_assert!((0.0..=0.95).contains(&facts.confidence));
        prop_assert!(req.estimated_tokens() >= 1);
    }

    /// Classification is a pure function of the request (idempotent).
    #[test]
    fn classify_idempotent(
        prompt in prop::collection::vec(prop::char::range(' ', '~'), 0..256)
            .prop_map(|c| c.into_iter().collect::<String>()),
        message_count in 0u32..32,
        tool_count in 0u32..16,
        has_images in any::<bool>(),
    ) {
        let req = ClassifyRequest {
            prompt,
            message_count,
            tool_count,
            has_images,
        };
        prop_assert_eq!(classify_features(&req), classify_features(&req));
    }

    /// estimated_tokens is at least 1 and monotonic in prompt length for ASCII.
    #[test]
    fn estimated_tokens_monotonic(
        prefix in prop::collection::vec(prop::char::range('a', 'z'), 0..200),
        extra in prop::collection::vec(prop::char::range('a', 'z'), 0..200),
    ) {
        let short: String = prefix.into_iter().collect();
        let mut long = short.clone();
        long.extend(extra);
        let a = ClassifyRequest::from_prompt(short).estimated_tokens();
        let b = ClassifyRequest::from_prompt(long).estimated_tokens();
        prop_assert!(a >= 1);
        prop_assert!(b >= a);
    }
}

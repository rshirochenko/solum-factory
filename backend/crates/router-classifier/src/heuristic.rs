//! Pure-Rust in-process feature / token / tool / message-depth classifier.
//!
//! Sub-millisecond on typical prompts; never calls out of process.

use async_trait::async_trait;
use tracing::debug;

use crate::client::{ClassificationFacts, ClassifierClient, ClassifyRequest, ComplexityTier};
use crate::error::ClassifierError;

/// Heuristic feature classifier: token length, tools, depth, and keyword domain.
#[derive(Debug, Default, Clone, Copy)]
pub struct HeuristicFeatureClassifier;

#[async_trait]
impl ClassifierClient for HeuristicFeatureClassifier {
    async fn classify(
        &self,
        request: &ClassifyRequest,
    ) -> Result<ClassificationFacts, ClassifierError> {
        Ok(classify_features(request))
    }
}

/// Synchronous feature walk used by [`HeuristicFeatureClassifier`] and unit tests.
pub fn classify_features(request: &ClassifyRequest) -> ClassificationFacts {
    let tokens = request.estimated_tokens();
    let task_domain = detect_task_domain(&request.prompt);
    let complexity = complexity_tier(request, tokens, &task_domain);
    let (cost_sensitivity, latency_sensitivity) = sensitivities(complexity, tokens, request);
    let confidence = confidence_score(request, tokens, &task_domain);

    debug!(
        tokens,
        messages = request.message_count,
        tools = request.tool_count,
        has_images = request.has_images,
        domain = %task_domain,
        complexity = complexity.as_str(),
        "heuristic feature classifier"
    );

    ClassificationFacts {
        task_domain,
        complexity,
        cost_sensitivity,
        latency_sensitivity,
        confidence,
    }
}

fn detect_task_domain(prompt: &str) -> String {
    let lower = prompt.to_ascii_lowercase();
    let scored = [
        (
            "code",
            [
                "fn ",
                "function ",
                "```",
                "rust",
                "python",
                "typescript",
                "compile",
                "stack trace",
                "bug",
                "refactor",
                "pull request",
                "cargo ",
                "npm ",
            ]
            .as_slice(),
        ),
        (
            "math",
            [
                "prove ",
                "theorem",
                "integral",
                "derivative",
                "equation",
                "algebra",
                "probability",
                "∑",
                "√",
            ]
            .as_slice(),
        ),
        (
            "writing",
            [
                "essay",
                "blog post",
                "rewrite",
                "tone",
                "copyedit",
                "press release",
                "marketing",
            ]
            .as_slice(),
        ),
        (
            "research",
            [
                "summarize",
                "compare",
                "cite",
                "literature",
                "survey",
                "sources",
            ]
            .as_slice(),
        ),
    ];

    let mut best = ("chat", 0usize);
    for (domain, needles) in scored {
        let hits = needles.iter().filter(|n| lower.contains(*n)).count();
        if hits > best.1 {
            best = (domain, hits);
        }
    }
    best.0.to_string()
}

fn complexity_tier(request: &ClassifyRequest, tokens: u32, domain: &str) -> ComplexityTier {
    let mut score: i32 = 0;
    if tokens > 6_000 {
        score += 2;
    } else if tokens > 1_200 {
        score += 1;
    }
    if request.tool_count > 0 {
        score += 1;
    }
    if request.tool_count > 4 {
        score += 1;
    }
    if request.message_count > 12 {
        score += 1;
    }
    if request.message_count > 24 {
        score += 1;
    }
    if request.has_images {
        score += 1;
    }
    if domain == "code" || domain == "math" {
        score += 1;
    }
    if domain == "research" {
        score += 1;
    }

    match score {
        ..=1 => ComplexityTier::Low,
        2..=3 => ComplexityTier::Mid,
        _ => ComplexityTier::High,
    }
}

/// Cost-sensitivity axis for a complexity tier (unit interval).
///
/// Extracted so Kani can prove the production match, not a harness-local copy.
pub fn cost_sensitivity_for_tier(complexity: ComplexityTier) -> f64 {
    match complexity {
        ComplexityTier::Low => 0.75,
        ComplexityTier::Mid => 0.45,
        ComplexityTier::High => 0.20,
    }
}

fn sensitivities(complexity: ComplexityTier, tokens: u32, request: &ClassifyRequest) -> (f64, f64) {
    let cost = cost_sensitivity_for_tier(complexity);
    let mut latency = match complexity {
        ComplexityTier::Low => 0.70,
        ComplexityTier::Mid => 0.40,
        ComplexityTier::High => 0.15,
    };
    if tokens < 200 && request.tool_count == 0 {
        latency = (latency + 0.15_f64).min(1.0);
    }
    if request.has_images {
        latency = (latency - 0.10_f64).max(0.0);
    }
    (cost, latency)
}

fn confidence_score(request: &ClassifyRequest, tokens: u32, domain: &str) -> f64 {
    confidence_score_parts(
        !request.prompt.trim().is_empty(),
        tokens,
        domain != "chat",
        request.tool_count > 0 || request.has_images,
    )
}

/// Pure confidence assembly (no string walks) — Kani-friendly entry point.
pub fn confidence_score_parts(
    nonempty_prompt: bool,
    tokens: u32,
    known_domain: bool,
    tools_or_images: bool,
) -> f64 {
    let mut confidence: f64 = 0.55;
    if nonempty_prompt {
        confidence += 0.15;
    }
    if tokens > 40 {
        confidence += 0.10;
    }
    if known_domain {
        confidence += 0.10;
    }
    if tools_or_images {
        confidence += 0.05;
    }
    confidence.min(0.95)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_chat_is_low_complexity() {
        let facts = classify_features(&ClassifyRequest::from_prompt("hi there"));
        assert_eq!(facts.task_domain, "chat");
        assert_eq!(facts.complexity, ComplexityTier::Low);
        assert!(facts.cost_sensitivity > 0.5);
    }

    #[test]
    fn code_with_tools_raises_complexity() {
        let req = ClassifyRequest {
            prompt: "Please refactor this rust fn and fix the compile error in cargo test".into(),
            message_count: 6,
            tool_count: 3,
            has_images: false,
        };
        let facts = classify_features(&req);
        assert_eq!(facts.task_domain, "code");
        assert!(matches!(
            facts.complexity,
            ComplexityTier::Mid | ComplexityTier::High
        ));
    }

    #[test]
    fn deep_thread_and_images_are_high() {
        let req = ClassifyRequest {
            prompt: "x".repeat(8_000),
            message_count: 30,
            tool_count: 5,
            has_images: true,
        };
        let facts = classify_features(&req);
        assert_eq!(facts.complexity, ComplexityTier::High);
        assert!(facts.cost_sensitivity < 0.4);
    }

    #[test]
    fn clear_prompts_pick_distinct_domain_labels() {
        assert_eq!(
            classify_features(&ClassifyRequest::from_prompt(
                "please prove this theorem and solve the integral equation"
            ))
            .task_domain,
            "math"
        );
        assert_eq!(
            classify_features(&ClassifyRequest::from_prompt(
                "rewrite this essay tone for a marketing blog post press release"
            ))
            .task_domain,
            "writing"
        );
        assert_eq!(
            classify_features(&ClassifyRequest::from_prompt(
                "summarize and compare the literature survey cite sources"
            ))
            .task_domain,
            "research"
        );
        assert_eq!(
            classify_features(&ClassifyRequest::from_prompt(
                "fix the rust compile bug in this cargo stack trace pull request"
            ))
            .task_domain,
            "code"
        );
    }

    #[test]
    fn token_thresholds_move_complexity_bands() {
        // Exactly 1200 tokens: below the mid-length bump (> 1200).
        // Pair with code so a `>= 1200` mutant tips Low→Mid (score 2).
        let at_1200 = ClassifyRequest {
            prompt: format!("{} rust compile", "x".repeat(4_787)),
            message_count: 1,
            tool_count: 0,
            has_images: false,
        };
        assert_eq!(at_1200.prompt.len(), 4_800);
        assert_eq!(at_1200.estimated_tokens(), 1_200);
        let at_1200_facts = classify_features(&at_1200);
        assert_eq!(at_1200_facts.task_domain, "code");
        assert_eq!(at_1200_facts.complexity, ComplexityTier::Low);

        // 1201 tokens → +1 → Mid when paired with a code domain bump.
        let just_over = ClassifyRequest {
            prompt: format!("{} rust fn", "x".repeat(4_800)),
            message_count: 1,
            tool_count: 0,
            has_images: false,
        };
        assert!(just_over.estimated_tokens() > 1_200);
        assert_eq!(just_over.estimated_tokens() < 6_000, true);
        let facts = classify_features(&just_over);
        assert_eq!(facts.task_domain, "code");
        assert_eq!(facts.complexity, ComplexityTier::Mid);

        // Exactly 6000 tokens stays on the mid-length (+1) path, not the +2 high path.
        let at_6000 = ClassifyRequest {
            prompt: "x".repeat(24_000),
            message_count: 1,
            tool_count: 0,
            has_images: false,
        };
        assert_eq!(at_6000.estimated_tokens(), 6_000);
        assert_eq!(classify_features(&at_6000).complexity, ComplexityTier::Low);

        // > 6000 (+2) + tools (+1) + images (+1) → High.
        let over_6000 = ClassifyRequest {
            prompt: "x".repeat(24_004),
            message_count: 1,
            tool_count: 1,
            has_images: true,
        };
        assert!(over_6000.estimated_tokens() > 6_000);
        assert_eq!(
            classify_features(&over_6000).complexity,
            ComplexityTier::High
        );
    }

    #[test]
    fn tool_and_message_thresholds_are_strict_gt() {
        // tool_count == 4: one tool bump only (not the >4 second bump).
        // code (+1) + tools>0 (+1) = 2 → Mid. >=4 would add the second bump → 3 still Mid,
        // so pair with images to make the second tool bump tip into High.
        let four_tools = ClassifyRequest {
            prompt: "refactor this rust fn".into(),
            message_count: 1,
            tool_count: 4,
            has_images: true,
        };
        // code + tools>0 + images = 3 → Mid. If >4 became >=4, +1 more → High.
        assert_eq!(
            classify_features(&four_tools).complexity,
            ComplexityTier::Mid
        );

        let five_tools = ClassifyRequest {
            prompt: "refactor this rust fn".into(),
            message_count: 1,
            tool_count: 5,
            has_images: true,
        };
        // code + tools>0 + tools>4 + images = 4 → High
        assert_eq!(
            classify_features(&five_tools).complexity,
            ComplexityTier::High
        );

        // message_count == 12 stays Mid; == 13 tips High when already at score 3.
        // code (+1) + tools>0 (+1) + images (+1) = 3 Mid without >12.
        // >=12 mutant would bump twelve → High.
        let twelve_msgs = ClassifyRequest {
            prompt: "refactor this rust fn".into(),
            message_count: 12,
            tool_count: 1,
            has_images: true,
        };
        assert_eq!(
            classify_features(&twelve_msgs).complexity,
            ComplexityTier::Mid
        );

        let thirteen_msgs = ClassifyRequest {
            prompt: "refactor this rust fn".into(),
            message_count: 13,
            tool_count: 1,
            has_images: true,
        };
        // code + tools + images + >12 = 4 → High
        assert_eq!(
            classify_features(&thirteen_msgs).complexity,
            ComplexityTier::High
        );

        // message_count == 24: >12 already applied, but not >24.
        // code + tools + >12 = 3 Mid; ==25 adds >24 → High.
        let twenty_four = ClassifyRequest {
            prompt: "refactor this rust fn".into(),
            message_count: 24,
            tool_count: 1,
            has_images: false,
        };
        assert_eq!(
            classify_features(&twenty_four).complexity,
            ComplexityTier::Mid
        );

        let twenty_five = ClassifyRequest {
            prompt: "refactor this rust fn".into(),
            message_count: 25,
            tool_count: 1,
            has_images: false,
        };
        assert_eq!(
            classify_features(&twenty_five).complexity,
            ComplexityTier::High
        );
    }

    #[test]
    fn mid_band_is_not_collapsed_into_high() {
        // score == 2 must map to Mid (kills deleted 2..=3 match arm → High).
        let req = ClassifyRequest {
            prompt: "please refactor this rust fn".into(),
            message_count: 1,
            tool_count: 1,
            has_images: false,
        };
        let facts = classify_features(&req);
        assert_eq!(facts.task_domain, "code");
        assert_eq!(facts.complexity, ComplexityTier::Mid);
        assert!((facts.cost_sensitivity - 0.45).abs() < 1e-9);
    }

    #[test]
    fn research_domain_bumps_complexity_like_code() {
        let chat = ClassifyRequest {
            prompt: "hello friend".into(),
            message_count: 1,
            tool_count: 1,
            has_images: false,
        };
        let research = ClassifyRequest {
            prompt: "summarize the literature and cite sources for a survey".into(),
            message_count: 1,
            tool_count: 1,
            has_images: false,
        };
        assert_eq!(classify_features(&chat).complexity, ComplexityTier::Low);
        assert_eq!(classify_features(&research).complexity, ComplexityTier::Mid);
    }

    #[test]
    fn images_and_zero_tools_shift_latency_sensitivity() {
        let base = classify_features(&ClassifyRequest {
            prompt: "hi".into(),
            message_count: 1,
            tool_count: 0,
            has_images: false,
        });
        // Low complexity + short + no tools → latency boosted toward 0.85.
        assert!((base.latency_sensitivity - 0.85).abs() < 1e-9);

        let with_tools = classify_features(&ClassifyRequest {
            prompt: "hi".into(),
            message_count: 1,
            tool_count: 1,
            has_images: false,
        });
        // Short+tools must NOT get the boost (kills && → ||). Mid latency base 0.40.
        // tool_count>0 alone → Mid complexity (score 1… wait score=1 is still Low!).
        // score: tools>0 → +1 → Low (..=1). latency base 0.70, no short boost.
        assert_eq!(with_tools.complexity, ComplexityTier::Low);
        assert!((with_tools.latency_sensitivity - 0.70).abs() < 1e-9);

        let with_images = classify_features(&ClassifyRequest {
            prompt: "hi".into(),
            message_count: 1,
            tool_count: 0,
            has_images: true,
        });
        // images: complexity Mid (score 1 from images… score=+1 → Low), latency 0.85-0.10.
        // has_images → +1 → Low; short boost then -0.10 → 0.75.
        assert!((with_images.latency_sensitivity - 0.75).abs() < 1e-9);

        // tokens == 200 must not get the short-prompt boost (< 200 is strict).
        let at_200 = classify_features(&ClassifyRequest {
            prompt: "x".repeat(800),
            message_count: 1,
            tool_count: 0,
            has_images: false,
        });
        assert_eq!(at_200.complexity, ComplexityTier::Low);
        assert!((at_200.latency_sensitivity - 0.70).abs() < 1e-9);
    }

    #[test]
    fn confidence_bounds_track_prompt_domain_and_tools() {
        let empty = classify_features(&ClassifyRequest {
            prompt: "   ".into(),
            message_count: 1,
            tool_count: 0,
            has_images: false,
        });
        assert!((empty.confidence - 0.55).abs() < 1e-9);

        let chat = classify_features(&ClassifyRequest::from_prompt("hi there friend"));
        // non-empty +0.15 → 0.70; tokens typically ≤40 for short prompt.
        assert!(chat.confidence >= 0.70);
        assert!(chat.confidence < 0.90);

        let code = classify_features(&ClassifyRequest {
            prompt: "please refactor this rust fn and fix the cargo compile error stack trace"
                .into(),
            message_count: 1,
            tool_count: 2,
            has_images: false,
        });
        // non-empty + domain + tools; must exceed chat and stay ≤ 0.95
        assert!(code.confidence > chat.confidence);
        assert!(code.confidence <= 0.95);

        let saturated = classify_features(&ClassifyRequest {
            prompt: format!(
                "please refactor this rust fn compile bug {}",
                "word ".repeat(50)
            ),
            message_count: 1,
            tool_count: 3,
            has_images: true,
        });
        assert!((saturated.confidence - 0.95).abs() < 1e-9);
    }

    #[test]
    fn confidence_token_and_modality_thresholds_are_strict() {
        // tokens == 40: no length bump; == 41 adds +0.10.
        // Base 0.55 + non-empty 0.15 = 0.70 (chat domain, no tools/images).
        let at_40 = ClassifyRequest {
            prompt: "x".repeat(160),
            message_count: 1,
            tool_count: 0,
            has_images: false,
        };
        assert_eq!(at_40.estimated_tokens(), 40);
        assert!((classify_features(&at_40).confidence - 0.70).abs() < 1e-9);

        let at_41 = ClassifyRequest {
            prompt: "x".repeat(164),
            message_count: 1,
            tool_count: 0,
            has_images: false,
        };
        assert_eq!(at_41.estimated_tokens(), 41);
        assert!((classify_features(&at_41).confidence - 0.80).abs() < 1e-9);

        // tool_count>0 OR has_images must each alone bump +0.05 (kills || → &&).
        let tools_only = classify_features(&ClassifyRequest {
            prompt: "hi".into(),
            message_count: 1,
            tool_count: 1,
            has_images: false,
        });
        assert!((tools_only.confidence - 0.75).abs() < 1e-9);

        let images_only = classify_features(&ClassifyRequest {
            prompt: "hi".into(),
            message_count: 1,
            tool_count: 0,
            has_images: true,
        });
        assert!((images_only.confidence - 0.75).abs() < 1e-9);
    }

    #[tokio::test]
    async fn async_trait_matches_sync_helper() {
        let req = ClassifyRequest::from_prompt("summarize the literature survey");
        let via_trait = HeuristicFeatureClassifier
            .classify(&req)
            .await
            .expect("classify");
        let via_helper = classify_features(&req);
        assert_eq!(via_trait, via_helper);
    }

    #[test]
    fn classify_stays_under_routing_budget() {
        let req = ClassifyRequest {
            prompt: "please refactor this rust fn and fix the cargo compile error".into(),
            message_count: 10,
            tool_count: 2,
            has_images: false,
        };
        // Warmup (debug builds are slower than release microbench targets).
        let _ = classify_features(&req);
        let mut max = std::time::Duration::ZERO;
        for _ in 0..200 {
            let start = std::time::Instant::now();
            let _ = classify_features(&req);
            max = max.max(start.elapsed());
        }
        assert!(
            max.as_millis() < 50,
            "single classify p100={max:?} exceeded 50ms routing budget"
        );
    }

    #[test]
    fn confidence_parts_never_exceed_95() {
        assert!((0.0..=0.95).contains(&confidence_score_parts(true, u32::MAX, true, true)));
        assert!((0.0..=0.95).contains(&confidence_score_parts(false, 0, false, false)));
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    fn confidence_score_parts_bounded() {
        let nonempty: bool = kani::any();
        let tokens: u32 = kani::any();
        let known_domain: bool = kani::any();
        let tools_or_images: bool = kani::any();
        let c = confidence_score_parts(nonempty, tokens, known_domain, tools_or_images);
        assert!(c.is_finite());
        assert!((0.55..=0.95).contains(&c));
    }

    #[kani::proof]
    fn sensitivity_cost_axis_in_unit_interval() {
        // Enumerate ComplexityTier — proves the production helper, not a local copy.
        let complexity = match kani::any::<u8>() % 3 {
            0 => ComplexityTier::Low,
            1 => ComplexityTier::Mid,
            _ => ComplexityTier::High,
        };
        let cost = cost_sensitivity_for_tier(complexity);
        assert!(cost.is_finite());
        assert!((0.0..=1.0).contains(&cost));
    }
}

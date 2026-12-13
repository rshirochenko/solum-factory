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
    } else if request.message_count > 4 {
        score += 0; // shallow multi-turn stays at base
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

fn sensitivities(complexity: ComplexityTier, tokens: u32, request: &ClassifyRequest) -> (f64, f64) {
    let cost = match complexity {
        ComplexityTier::Low => 0.75,
        ComplexityTier::Mid => 0.45,
        ComplexityTier::High => 0.20,
    };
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
    let mut confidence: f64 = 0.55;
    if !request.prompt.trim().is_empty() {
        confidence += 0.15;
    }
    if tokens > 40 {
        confidence += 0.10;
    }
    if domain != "chat" {
        confidence += 0.10;
    }
    if request.tool_count > 0 || request.has_images {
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
}

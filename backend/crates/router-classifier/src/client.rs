use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::ClassifierError;

/// Complexity / difficulty band used by HMM selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ComplexityTier {
    #[default]
    Low,
    Mid,
    High,
}

impl ComplexityTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Mid => "mid",
            Self::High => "high",
        }
    }
}

/// Inputs for in-process (or future external) classification.
///
/// The classifier returns facts only — it never picks a model.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClassifyRequest {
    /// Concatenated user/assistant text used for token/feature heuristics.
    pub prompt: String,
    /// Conversation turn depth (messages in the thread).
    pub message_count: u32,
    /// Number of tools / functions offered on the request.
    pub tool_count: u32,
    /// Whether the request includes image content.
    pub has_images: bool,
}

impl ClassifyRequest {
    pub fn from_prompt(prompt: impl Into<String>) -> Self {
        Self {
            prompt: prompt.into(),
            message_count: 1,
            tool_count: 0,
            has_images: false,
        }
    }

    /// Rough token estimate (~4 chars / token) for feature scoring.
    pub fn estimated_tokens(&self) -> u32 {
        (self.prompt.len() as u32).div_ceil(4).max(1)
    }
}

/// Facts produced by a classifier; never picks a model.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClassificationFacts {
    /// Coarse task domain label (e.g. `chat`, `code`, `math`, `writing`).
    pub task_domain: String,
    /// Complexity / difficulty tier.
    pub complexity: ComplexityTier,
    /// Preference for cheaper arms (`0.0` = ignore cost, `1.0` = strongly prefer cheap).
    pub cost_sensitivity: f64,
    /// Preference for lower-latency arms (`0.0`..=`1.0`).
    pub latency_sensitivity: f64,
    /// Classifier confidence (`0.0`..=`1.0`).
    pub confidence: f64,
}

impl Default for ClassificationFacts {
    fn default() -> Self {
        Self {
            task_domain: "baseline".to_string(),
            complexity: ComplexityTier::Low,
            cost_sensitivity: 0.5,
            latency_sensitivity: 0.5,
            confidence: 1.0,
        }
    }
}

impl ClassificationFacts {
    /// Deterministic baseline facts used by [`crate::StubClassifier`].
    pub fn baseline() -> Self {
        Self {
            task_domain: "baseline".to_string(),
            complexity: ComplexityTier::Low,
            cost_sensitivity: 0.55,
            latency_sensitivity: 0.55,
            confidence: 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complexity_tier_as_str_labels() {
        assert_eq!(ComplexityTier::Low.as_str(), "low");
        assert_eq!(ComplexityTier::Mid.as_str(), "mid");
        assert_eq!(ComplexityTier::High.as_str(), "high");
    }

    #[test]
    fn from_prompt_seeds_single_turn_defaults() {
        let req = ClassifyRequest::from_prompt("hello");
        assert_eq!(req.prompt, "hello");
        assert_eq!(req.message_count, 1);
        assert_eq!(req.tool_count, 0);
        assert!(!req.has_images);
        // Default::default() leaves message_count at 0 — from_prompt must differ.
        assert_ne!(req, ClassifyRequest::default());
    }

    #[test]
    fn estimated_tokens_scales_with_prompt_and_floors_at_one() {
        assert_eq!(ClassifyRequest::from_prompt("").estimated_tokens(), 1);
        assert_eq!(ClassifyRequest::from_prompt("abcd").estimated_tokens(), 1);
        assert_eq!(
            ClassifyRequest::from_prompt("abcdefgh").estimated_tokens(),
            2
        );
        let long = ClassifyRequest::from_prompt("x".repeat(4_800));
        assert_eq!(long.estimated_tokens(), 1_200);
    }

    #[test]
    fn baseline_facts_differ_from_default_sensitivities() {
        let baseline = ClassificationFacts::baseline();
        let default = ClassificationFacts::default();
        assert_eq!(baseline.task_domain, "baseline");
        assert_eq!(baseline.complexity, ComplexityTier::Low);
        assert!((baseline.confidence - 1.0).abs() < f64::EPSILON);
        assert!((baseline.cost_sensitivity - 0.55).abs() < f64::EPSILON);
        assert!((baseline.latency_sensitivity - 0.55).abs() < f64::EPSILON);
        // Default uses 0.5 / 0.5 — catching baseline → Default::default() mutants.
        assert!((default.cost_sensitivity - 0.5).abs() < f64::EPSILON);
        assert_ne!(baseline.cost_sensitivity, default.cost_sensitivity);
        assert_ne!(baseline.latency_sensitivity, default.latency_sensitivity);
    }
}

/// Pluggable classifier surface (in-process by default; optional HTTP later).
///
/// Implementations must be pure Rust in the router runtime — no Python sidecars.
#[async_trait]
pub trait ClassifierClient: Send + Sync {
    /// Classify a request into routing facts.
    async fn classify(
        &self,
        request: &ClassifyRequest,
    ) -> Result<ClassificationFacts, ClassifierError>;
}

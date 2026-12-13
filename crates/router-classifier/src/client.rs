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

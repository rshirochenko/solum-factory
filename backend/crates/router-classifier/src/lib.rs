//! In-process classifier (stub + heuristic feature scoring). No Python runtime.

pub mod client;
pub mod error;
pub mod gemini;
pub mod heuristic;
pub mod json_scan;
pub mod stub;

pub use client::{ClassificationFacts, ClassifierClient, ClassifyRequest, ComplexityTier};
pub use error::ClassifierError;
pub use gemini::{classify_gemini_last_kind, classify_request_from_gemini, GeminiMessageKind};
pub use heuristic::{
    classify_features, confidence_score_parts, cost_sensitivity_for_tier,
    HeuristicFeatureClassifier,
};
pub use json_scan::{json_has_images, json_tool_count, MAX_CLASSIFIER_JSON_DEPTH};
pub use stub::StubClassifier;

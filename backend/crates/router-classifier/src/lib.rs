//! In-process classifier (stub + heuristic feature scoring). No Python runtime.

pub mod client;
pub mod error;
pub mod gemini;
pub mod heuristic;
pub mod stub;

pub use client::{ClassificationFacts, ClassifierClient, ClassifyRequest, ComplexityTier};
pub use error::ClassifierError;
pub use gemini::{classify_gemini_last_kind, classify_request_from_gemini, GeminiMessageKind};
pub use heuristic::{
    classify_features, confidence_score_parts, cost_sensitivity_for_tier,
    HeuristicFeatureClassifier,
};
pub use stub::StubClassifier;

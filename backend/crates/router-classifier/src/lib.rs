//! In-process classifier (stub + heuristic feature scoring). No Python runtime.

pub mod client;
pub mod error;
pub mod heuristic;
pub mod stub;

pub use client::{ClassificationFacts, ClassifierClient, ClassifyRequest, ComplexityTier};
pub use error::ClassifierError;
pub use heuristic::{
    classify_features, confidence_score_parts, cost_sensitivity_for_tier,
    HeuristicFeatureClassifier,
};
pub use stub::StubClassifier;

//! In-process classifier (stub + heuristic feature scoring). No Python runtime.

pub mod client;
pub mod error;
pub mod heuristic;
pub mod stub;

pub use client::{ClassificationFacts, ClassifierClient, ClassifyRequest, ComplexityTier};
pub use error::ClassifierError;
pub use heuristic::{classify_features, HeuristicFeatureClassifier};
pub use stub::StubClassifier;

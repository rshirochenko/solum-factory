//! Deterministic HMM / scoring selection (in-process; no Python sidecar).

pub mod config;
pub mod error;
pub mod selection;
pub mod strategy;
pub mod stub;

pub use config::{ClassifierFailureMode, HmmConfig};
pub use error::HmmError;
pub use selection::{
    effective_alpha, score_components, select_arm, select_first_model, target_tier,
    ScoreComponents, ScoredArm,
};
pub use strategy::{classify_and_select, classify_request_from_route, HmmStrategy};
pub use stub::{StubStrategy, DEFAULT_BASELINE_MODEL};

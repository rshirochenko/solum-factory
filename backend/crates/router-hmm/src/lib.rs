//! Deterministic HMM / scoring selection (in-process; no Python sidecar).

pub mod armid;
pub mod config;
pub mod distribution;
pub mod error;
pub mod groups;
pub mod roster;
pub mod selection;
pub mod strategy;
pub mod stub;

pub use armid::{catalog_id_for_roster, split_effort};
pub use config::{ClassifierFailureMode, HmmConfig};
pub use distribution::{
    production_bucket_weights, roster_from_catalog, routing_distribution,
    routing_distribution_with_options, BucketWeight, DistributionOptions,
};
pub use error::HmmError;
pub use groups::{
    arm_order, effective_alpha as roster_effective_alpha, scores, select_groups_with_preference,
    Group, Pick, ScoresByGroup,
};
pub use roster::{ArmIndices, Cluster, Harness, Ranking, Roster, SchemaVersion};
pub use selection::{
    effective_alpha, score_components, select_arm, select_first_model, target_tier,
    ScoreComponents, ScoredArm,
};
pub use strategy::{classify_and_select, classify_request_from_route, HmmStrategy};
pub use stub::{StubStrategy, DEFAULT_BASELINE_MODEL};

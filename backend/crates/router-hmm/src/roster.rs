//! Minimal HMM roster types for routing-distribution projection.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Roster schema version (upstream `rosterdata.SchemaVersion`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SchemaVersion(pub String);

impl SchemaVersion {
    pub const V7: &'static str = "hmm_router_cluster_roster_v7";
    pub const POLICY_V1: &'static str = "hmm_go_selection_policy_v1";

    pub fn v7() -> Self {
        Self(Self::V7.into())
    }

    pub fn policy_v1() -> Self {
        Self(Self::POLICY_V1.into())
    }

    pub fn is_dynamic(&self) -> bool {
        matches!(
            self.0.as_str(),
            Self::V7 | "hmm_router_cluster_roster_v7_5c" | Self::POLICY_V1
        )
    }
}

/// Client harness pin key (upstream `rosterdata.Harness`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Harness(pub String);

impl Harness {
    pub const CLAUDE_CODE: &'static str = "claude_code";
    pub const CODEX: &'static str = "codex";
    pub const ALL: &'static str = "*";

    pub fn claude_code() -> Self {
        Self(Self::CLAUDE_CODE.into())
    }

    pub fn codex() -> Self {
        Self(Self::CODEX.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Harness {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}

impl From<String> for Harness {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// WII / WPI arm indices used by live preference scoring.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct ArmIndices {
    pub wii: f64,
    pub wpi: f64,
}

/// Per-cluster ranking knobs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ranking {
    pub alpha: HashMap<String, f64>,
    pub alpha_min: HashMap<String, f64>,
    pub alpha_max: HashMap<String, f64>,
    pub quality_bias_neutral: f64,
}

/// One complexity cluster and its arms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Cluster {
    pub arms: Vec<String>,
    pub arms_by_harness: HashMap<Harness, Vec<String>>,
    pub arm_scores: HashMap<String, f64>,
    pub arm_indices: HashMap<String, ArmIndices>,
    pub manual_pins_by_harness: HashMap<Harness, Vec<String>>,
    pub preferred_vendors_by_harness: HashMap<Harness, Vec<String>>,
}

/// In-process HMM roster used by routing distribution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Roster {
    pub schema_version: SchemaVersion,
    pub ranking: Ranking,
    pub clusters: HashMap<String, Cluster>,
}

impl Default for Ranking {
    fn default() -> Self {
        Self {
            alpha: HashMap::new(),
            alpha_min: HashMap::new(),
            alpha_max: HashMap::new(),
            quality_bias_neutral: 0.7,
        }
    }
}

impl Default for Roster {
    fn default() -> Self {
        Self {
            schema_version: SchemaVersion::v7(),
            ranking: Ranking::default(),
            clusters: HashMap::new(),
        }
    }
}

impl Roster {
    pub fn is_dynamic(&self) -> bool {
        self.schema_version.is_dynamic()
    }
}

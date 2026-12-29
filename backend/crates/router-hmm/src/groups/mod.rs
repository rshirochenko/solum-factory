//! Within-cluster arm order + preference scoring for distribution projection.

mod scoring;
mod selection;

#[cfg(test)]
mod tests;

use std::collections::HashMap;

pub use scoring::{effective_alpha, scores};
pub use selection::{arm_order, select_groups_with_preference};

#[cfg(test)]
#[allow(unused_imports)]
use selection::preference_order;

/// Selected arm within a complexity group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub group: String,
    pub arm: String,
    pub fallback_depth: usize,
    pub harness_order: bool,
}

/// Complexity group label wrapper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub label: String,
}

/// Per-group arm scores (`group → arm → score`).
pub type ScoresByGroup = HashMap<String, HashMap<String, f32>>;

impl Group {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
        }
    }
}

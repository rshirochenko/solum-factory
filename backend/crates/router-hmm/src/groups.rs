//! Within-cluster arm order + preference scoring for distribution projection.

use std::collections::HashMap;

use crate::roster::{Cluster, Harness, Roster};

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

/// Arm order for a cluster, preferring harness-specific pins when present.
pub fn arm_order(cluster: &Cluster, harness: &str) -> (Vec<String>, bool) {
    let exact = Harness::from(harness);
    if let Some(arms) = cluster.arms_by_harness.get(&exact) {
        if !arms.is_empty() {
            return (arms.clone(), true);
        }
    }
    let normalized = Harness::from(harness.replace('-', "_"));
    if normalized != exact {
        if let Some(arms) = cluster.arms_by_harness.get(&normalized) {
            if !arms.is_empty() {
                return (arms.clone(), true);
            }
        }
    }
    (cluster.arms.clone(), false)
}

/// Pick the first eligible arm after preference reordering.
pub fn select_groups_with_preference(
    roster: &Roster,
    groups: &[Group],
    harness: &str,
    candidates: &HashMap<String, ()>,
    quality_bias: Option<f64>,
) -> Option<(Pick, ScoresByGroup)> {
    let mut scores_by_group: ScoresByGroup = ScoresByGroup::new();
    let mut orders_by_group: HashMap<String, Vec<String>> = HashMap::new();

    for group in groups {
        let Some(cluster) = roster.clusters.get(&group.label) else {
            continue;
        };
        let scores = scores(roster, &group.label, cluster, quality_bias);
        scores_by_group.insert(group.label.clone(), scores.clone());
        let (order, _) = arm_order(cluster, harness);
        let ranked = preference_order(
            roster,
            cluster,
            harness,
            &order,
            quality_bias,
            false,
            &scores,
        );
        orders_by_group.insert(group.label.clone(), ranked);
    }

    let mut depth = 0usize;
    for group in groups {
        let Some(cluster) = roster.clusters.get(&group.label) else {
            depth += 1;
            continue;
        };
        let (base_order, harness_specific) = arm_order(cluster, harness);
        let order = orders_by_group
            .get(&group.label)
            .cloned()
            .unwrap_or(base_order);
        for arm in order {
            let (base_id, _) = crate::armid::split_effort(&arm);
            if candidates.contains_key(base_id) {
                return Some((
                    Pick {
                        group: group.label.clone(),
                        arm,
                        fallback_depth: depth,
                        harness_order: harness_specific,
                    },
                    scores_by_group,
                ));
            }
        }
        depth += 1;
    }
    None
}

/// Live preference scores for a cluster at `quality_bias`.
pub fn scores(
    roster: &Roster,
    label: &str,
    cluster: &Cluster,
    quality_bias: Option<f64>,
) -> HashMap<String, f32> {
    let neutral = roster.ranking.quality_bias_neutral;
    if quality_bias.is_none_or(|b| (b - neutral).abs() < f64::EPSILON) || !roster.is_dynamic() {
        return cluster
            .arm_scores
            .iter()
            .map(|(arm, score)| (arm.clone(), *score as f32))
            .collect();
    }
    let bias = quality_bias.unwrap_or(neutral);
    let alpha = effective_alpha(roster, label, bias);
    cluster
        .arm_indices
        .iter()
        .map(|(arm, indices)| {
            let score = alpha * indices.wii - (1.0 - alpha) * indices.wpi;
            (arm.clone(), score as f32)
        })
        .collect()
}

/// Effective alpha from roster ranking curves and quality bias.
pub fn effective_alpha(roster: &Roster, label: &str, quality_bias: f64) -> f64 {
    let quality_bias = quality_bias.clamp(0.0, 1.0);
    let neutral = roster.ranking.quality_bias_neutral;
    let default_alpha = roster.ranking.alpha.get(label).copied().unwrap_or(0.5);
    if quality_bias <= neutral {
        let alpha_min = roster
            .ranking
            .alpha_min
            .get(label)
            .copied()
            .unwrap_or(default_alpha);
        if neutral == 0.0 {
            return alpha_min;
        }
        alpha_min + (default_alpha - alpha_min) * (quality_bias / neutral)
    } else {
        let alpha_max = roster
            .ranking
            .alpha_max
            .get(label)
            .copied()
            .unwrap_or(default_alpha);
        if (1.0 - neutral).abs() < f64::EPSILON {
            return alpha_max;
        }
        default_alpha + (alpha_max - default_alpha) * ((quality_bias - neutral) / (1.0 - neutral))
    }
}

fn preference_order(
    roster: &Roster,
    cluster: &Cluster,
    harness: &str,
    order: &[String],
    quality_bias: Option<f64>,
    has_preference_inputs: bool,
    scores: &HashMap<String, f32>,
) -> Vec<String> {
    let neutral = roster.ranking.quality_bias_neutral;
    let bias_is_neutral = quality_bias.is_none_or(|b| (b - neutral).abs() < f64::EPSILON);
    if (bias_is_neutral || !roster.is_dynamic()) && !has_preference_inputs {
        return order.to_vec();
    }

    let mut pins = cluster
        .manual_pins_by_harness
        .get(&Harness::from(Harness::ALL))
        .cloned()
        .unwrap_or_default();
    pins.extend(harness_list(&cluster.manual_pins_by_harness, harness));
    let preferred_vendors = harness_list(&cluster.preferred_vendors_by_harness, harness);

    let pin_position: HashMap<&str, usize> = pins
        .iter()
        .enumerate()
        .map(|(i, arm)| (arm.as_str(), i))
        .collect();
    let positions: HashMap<&str, usize> = order
        .iter()
        .enumerate()
        .map(|(i, arm)| (arm.as_str(), i))
        .collect();

    let mut ranked = order.to_vec();
    ranked.sort_by(|left, right| {
        let left_pin = pin_position.get(left.as_str());
        let right_pin = pin_position.get(right.as_str());
        match (left_pin, right_pin) {
            (Some(_), None) => return std::cmp::Ordering::Less,
            (None, Some(_)) => return std::cmp::Ordering::Greater,
            (Some(l), Some(r)) if l != r => return l.cmp(r),
            _ => {}
        }

        let left_vendor = vendor_rank(left, &preferred_vendors);
        let right_vendor = vendor_rank(right, &preferred_vendors);
        if left_vendor != right_vendor {
            return left_vendor.cmp(&right_vendor);
        }

        let left_score = scores.get(left);
        let right_score = scores.get(right);
        match (left_score, right_score) {
            (Some(_), None) => return std::cmp::Ordering::Less,
            (None, Some(_)) => return std::cmp::Ordering::Greater,
            (Some(l), Some(r)) if (l - r).abs() > f32::EPSILON => {
                return r.partial_cmp(l).unwrap_or(std::cmp::Ordering::Equal)
            }
            _ => {}
        }

        positions
            .get(left.as_str())
            .copied()
            .unwrap_or(usize::MAX)
            .cmp(&positions.get(right.as_str()).copied().unwrap_or(usize::MAX))
    });
    ranked
}

fn harness_list(map: &HashMap<Harness, Vec<String>>, harness: &str) -> Vec<String> {
    let exact = Harness::from(harness);
    if let Some(arms) = map.get(&exact) {
        return arms.clone();
    }
    let normalized = Harness::from(harness.replace('-', "_"));
    map.get(&normalized).cloned().unwrap_or_default()
}

fn vendor_rank(arm: &str, preferred_vendors: &[String]) -> usize {
    let vendor = arm.split_once('/').map(|(v, _)| v).unwrap_or("");
    preferred_vendors
        .iter()
        .position(|v| v == vendor)
        .unwrap_or(usize::MAX)
}

use std::collections::HashMap;

use crate::roster::{Cluster, Harness, Roster};

use super::scoring::scores;
use super::{Group, Pick, ScoresByGroup};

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

pub(super) fn preference_order(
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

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roster::{ArmIndices, Ranking, SchemaVersion};
    use std::collections::HashMap;

    fn ranking() -> Ranking {
        Ranking {
            alpha: HashMap::from([("low".into(), 0.4)]),
            alpha_min: HashMap::from([("low".into(), 0.05)]),
            alpha_max: HashMap::from([("low".into(), 0.8)]),
            quality_bias_neutral: 0.7,
        }
    }

    #[test]
    fn arm_order_prefers_harness_pins_including_dash_normalization() {
        let cluster = Cluster {
            arms: vec!["openai/gpt-4.1-nano".into()],
            arms_by_harness: HashMap::from([(
                Harness::from("claude_code"),
                vec!["anthropic/claude-haiku-4-5".into()],
            )]),
            ..Cluster::default()
        };
        let (order, specific) = arm_order(&cluster, "claude_code");
        assert!(specific);
        assert_eq!(order, vec!["anthropic/claude-haiku-4-5".to_string()]);

        // Dash form normalizes to underscore harness key.
        let (order_dash, specific_dash) = arm_order(&cluster, "claude-code");
        assert!(specific_dash);
        assert_eq!(order_dash, vec!["anthropic/claude-haiku-4-5".to_string()]);

        let (fallback, specific_fallback) = arm_order(&cluster, "codex");
        assert!(!specific_fallback);
        assert_eq!(fallback, vec!["openai/gpt-4.1-nano".to_string()]);
    }

    #[test]
    fn effective_alpha_interpolates_below_and_above_neutral() {
        let roster = Roster {
            schema_version: SchemaVersion::v7(),
            ranking: ranking(),
            clusters: HashMap::new(),
        };
        // bias 0 → alpha_min
        assert!((effective_alpha(&roster, "low", 0.0) - 0.05).abs() < 1e-12);
        // bias = neutral → default alpha
        assert!((effective_alpha(&roster, "low", 0.7) - 0.4).abs() < 1e-12);
        // bias 1 → alpha_max
        assert!((effective_alpha(&roster, "low", 1.0) - 0.8).abs() < 1e-12);
        // midpoint below neutral: 0.35 → 0.05 + (0.4-0.05)*(0.35/0.7) = 0.225
        assert!((effective_alpha(&roster, "low", 0.35) - 0.225).abs() < 1e-12);
        // midpoint above: 0.85 → 0.4 + (0.8-0.4)*((0.85-0.7)/0.3) = 0.6
        assert!((effective_alpha(&roster, "low", 0.85) - 0.6).abs() < 1e-12);
    }

    #[test]
    fn scores_use_arm_scores_at_neutral_and_wii_formula_off_neutral() {
        let cluster = Cluster {
            arms: vec!["a".into(), "b".into()],
            arm_scores: HashMap::from([("a".into(), 30.0), ("b".into(), 25.0)]),
            arm_indices: HashMap::from([
                (
                    "a".into(),
                    ArmIndices {
                        wii: 90.0,
                        wpi: 10.0,
                    },
                ),
                (
                    "b".into(),
                    ArmIndices {
                        wii: 55.0,
                        wpi: 0.0,
                    },
                ),
            ]),
            ..Cluster::default()
        };
        let roster = Roster {
            schema_version: SchemaVersion::v7(),
            ranking: ranking(),
            clusters: HashMap::from([("low".into(), cluster.clone())]),
        };

        let at_neutral = scores(&roster, "low", &cluster, Some(0.7));
        assert!((at_neutral["a"] - 30.0).abs() < 1e-6);
        assert!((at_neutral["b"] - 25.0).abs() < 1e-6);

        // bias 0 → alpha 0.05: a=0.05*90-0.95*10=-5, b=0.05*55=2.75
        let at_zero = scores(&roster, "low", &cluster, Some(0.0));
        assert!((at_zero["a"] - (-5.0)).abs() < 1e-5);
        assert!((at_zero["b"] - 2.75).abs() < 1e-5);

        // Non-dynamic roster always uses ArmScores even off-neutral.
        let mut static_roster = roster.clone();
        static_roster.schema_version = SchemaVersion("v6".into());
        let static_scores = scores(&static_roster, "low", &cluster, Some(0.0));
        assert!((static_scores["a"] - 30.0).abs() < 1e-6);
    }

    #[test]
    fn select_groups_preference_flips_with_quality_bias() {
        let cluster = Cluster {
            arms: vec![
                "openai/gpt-4.1-nano".into(),
                "anthropic/claude-haiku-4-5".into(),
            ],
            arm_indices: HashMap::from([
                (
                    "openai/gpt-4.1-nano".into(),
                    ArmIndices {
                        wii: 90.0,
                        wpi: 10.0,
                    },
                ),
                (
                    "anthropic/claude-haiku-4-5".into(),
                    ArmIndices {
                        wii: 55.0,
                        wpi: 0.0,
                    },
                ),
            ]),
            ..Cluster::default()
        };
        let roster = Roster {
            schema_version: SchemaVersion::v7(),
            ranking: ranking(),
            clusters: HashMap::from([("low".into(), cluster)]),
        };
        let mut candidates = HashMap::new();
        candidates.insert("openai/gpt-4.1-nano".into(), ());
        candidates.insert("anthropic/claude-haiku-4-5".into(), ());

        let (low_bias, _) = select_groups_with_preference(
            &roster,
            &[Group::new("low")],
            "",
            &candidates,
            Some(0.0),
        )
        .expect("pick");
        assert_eq!(low_bias.arm, "anthropic/claude-haiku-4-5");
        assert_eq!(low_bias.fallback_depth, 0);

        let (high_bias, _) = select_groups_with_preference(
            &roster,
            &[Group::new("low")],
            "",
            &candidates,
            Some(1.0),
        )
        .expect("pick");
        assert_eq!(high_bias.arm, "openai/gpt-4.1-nano");
    }

    #[test]
    fn select_groups_increments_fallback_depth_when_leading_group_empty() {
        let roster = Roster {
            schema_version: SchemaVersion::v7(),
            ranking: ranking(),
            clusters: HashMap::from([
                (
                    "low".into(),
                    Cluster {
                        arms: vec!["missing".into()],
                        ..Cluster::default()
                    },
                ),
                (
                    "high".into(),
                    Cluster {
                        arms: vec!["openai/gpt-5".into()],
                        ..Cluster::default()
                    },
                ),
            ]),
        };
        let mut candidates = HashMap::new();
        candidates.insert("openai/gpt-5".into(), ());
        let (pick, _) = select_groups_with_preference(
            &roster,
            &[Group::new("low"), Group::new("high")],
            "",
            &candidates,
            Some(0.7),
        )
        .expect("pick");
        assert_eq!(pick.group, "high");
        assert_eq!(pick.fallback_depth, 1);
        assert_eq!(pick.arm, "openai/gpt-5");

        // Missing cluster label also advances depth (kills `+=`→`*=` on that branch).
        let (pick_missing, _) = select_groups_with_preference(
            &roster,
            &[Group::new("absent"), Group::new("high")],
            "",
            &candidates,
            Some(0.7),
        )
        .expect("pick");
        assert_eq!(pick_missing.fallback_depth, 1);
        assert_eq!(pick_missing.group, "high");
    }

    #[test]
    fn preference_order_honors_manual_pins_and_vendor_rank() {
        let cluster = Cluster {
            arms: vec![
                "openai/gpt-4.1-nano".into(),
                "anthropic/claude-haiku-4-5".into(),
                "x-ai/grok".into(),
            ],
            arm_indices: HashMap::from([
                (
                    "openai/gpt-4.1-nano".into(),
                    ArmIndices {
                        wii: 10.0,
                        wpi: 0.0,
                    },
                ),
                (
                    "anthropic/claude-haiku-4-5".into(),
                    ArmIndices {
                        wii: 90.0,
                        wpi: 0.0,
                    },
                ),
                (
                    "x-ai/grok".into(),
                    ArmIndices {
                        wii: 80.0,
                        wpi: 0.0,
                    },
                ),
            ]),
            manual_pins_by_harness: HashMap::from([(
                Harness::from(Harness::ALL),
                vec!["x-ai/grok".into(), "openai/gpt-4.1-nano".into()],
            )]),
            preferred_vendors_by_harness: HashMap::from([(
                Harness::from(""),
                vec!["anthropic".into(), "openai".into()],
            )]),
            ..Cluster::default()
        };
        let roster = Roster {
            schema_version: SchemaVersion::v7(),
            ranking: ranking(),
            clusters: HashMap::from([("low".into(), cluster.clone())]),
        };
        let score_map = scores(&roster, "low", &cluster, Some(1.0));
        let ranked = preference_order(
            &roster,
            &cluster,
            "",
            &cluster.arms,
            Some(1.0),
            false,
            &score_map,
        );
        // Pin order: grok then gpt-4.1-nano; unpinned anthropic last despite higher score.
        assert_eq!(ranked[0], "x-ai/grok");
        assert_eq!(ranked[1], "openai/gpt-4.1-nano");
        assert_eq!(ranked[2], "anthropic/claude-haiku-4-5");

        // Without pins, preferred vendor beats a higher-WII competitor.
        let low_score_preferred = Cluster {
            arms: vec![
                "openai/gpt-4.1-nano".into(),
                "anthropic/claude-haiku-4-5".into(),
            ],
            arm_indices: HashMap::from([
                (
                    "openai/gpt-4.1-nano".into(),
                    ArmIndices {
                        wii: 90.0,
                        wpi: 0.0,
                    },
                ),
                (
                    "anthropic/claude-haiku-4-5".into(),
                    ArmIndices {
                        wii: 10.0,
                        wpi: 0.0,
                    },
                ),
            ]),
            manual_pins_by_harness: HashMap::new(),
            preferred_vendors_by_harness: HashMap::from([(
                Harness::from("claude_code"),
                vec!["anthropic".into()],
            )]),
            ..Cluster::default()
        };
        let low_scores = scores(&roster, "low", &low_score_preferred, Some(1.0));
        let vendor_ranked = preference_order(
            &roster,
            &low_score_preferred,
            "claude_code",
            &low_score_preferred.arms,
            Some(1.0),
            false,
            &low_scores,
        );
        assert_eq!(
            vendor_ranked[0], "anthropic/claude-haiku-4-5",
            "preferred vendor must beat higher WII"
        );
        let no_pins = low_score_preferred;

        // Neutral bias short-circuits to original arm order.
        let neutral = preference_order(
            &roster,
            &no_pins,
            "claude_code",
            &no_pins.arms,
            Some(0.7),
            false,
            &score_map,
        );
        assert_eq!(neutral, no_pins.arms);
    }

    #[test]
    fn effective_alpha_handles_neutral_one_edge() {
        let roster = Roster {
            schema_version: SchemaVersion::v7(),
            ranking: Ranking {
                alpha: HashMap::from([("low".into(), 0.4)]),
                alpha_min: HashMap::from([("low".into(), 0.05)]),
                alpha_max: HashMap::from([("low".into(), 0.8)]),
                quality_bias_neutral: 1.0,
            },
            clusters: HashMap::new(),
        };
        assert!((effective_alpha(&roster, "low", 1.0) - 0.4).abs() < 1e-12);
        assert!((effective_alpha(&roster, "low", 0.0) - 0.05).abs() < 1e-12);
    }

    #[test]
    fn preference_order_ranks_by_score_when_unscored_arms_trail() {
        let cluster = Cluster {
            arms: vec!["scored-low".into(), "unscored".into(), "scored-high".into()],
            arm_indices: HashMap::from([
                (
                    "scored-low".into(),
                    ArmIndices {
                        wii: 10.0,
                        wpi: 0.0,
                    },
                ),
                (
                    "scored-high".into(),
                    ArmIndices {
                        wii: 90.0,
                        wpi: 0.0,
                    },
                ),
            ]),
            ..Cluster::default()
        };
        let roster = Roster {
            schema_version: SchemaVersion::v7(),
            ranking: ranking(),
            clusters: HashMap::from([("low".into(), cluster.clone())]),
        };
        let score_map = scores(&roster, "low", &cluster, Some(1.0));
        let ranked = preference_order(
            &roster,
            &cluster,
            "",
            &cluster.arms,
            Some(1.0),
            false,
            &score_map,
        );
        assert_eq!(ranked[0], "scored-high");
        assert_eq!(ranked[1], "scored-low");
        assert_eq!(ranked[2], "unscored");
    }
}

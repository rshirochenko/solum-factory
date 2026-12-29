use std::collections::HashMap;

use crate::roster::{Cluster, Roster};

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

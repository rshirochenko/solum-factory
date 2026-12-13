//! Deterministic within-pool arm selection (Solum port of `hmm/selection` scoring).
//!
//! Upstream scores roster arms as `alpha * WII - (1 - alpha) * WPI`. Here the same
//! shape is applied over catalog tier + pricing for the eligible candidate pool.

use router_classifier::{ClassificationFacts, ComplexityTier};
use router_core::{Candidates, Catalog, Model, Pricing, Tier};
use tracing::debug;

use crate::error::HmmError;

/// Scored arm ready for a [`router_core::Decision`].
#[derive(Debug, Clone, PartialEq)]
pub struct ScoredArm {
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub score: f64,
    pub group: String,
}

/// Components mirroring upstream `SelectionScoreComponents` (simplified).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScoreComponents {
    pub quality: f64,
    pub price: f64,
    pub latency: f64,
    pub total: f64,
}

/// Map classifier complexity onto a catalog quality tier.
pub fn target_tier(complexity: ComplexityTier) -> Tier {
    match complexity {
        ComplexityTier::Low => Tier::Low,
        ComplexityTier::Mid => Tier::Mid,
        ComplexityTier::High => Tier::High,
    }
}

/// Effective alpha from quality bias and cost sensitivity (clamped to `0..=1`).
///
/// Higher cost sensitivity lowers alpha (prefer cheaper arms).
pub fn effective_alpha(quality_bias: f64, cost_sensitivity: f64) -> f64 {
    let bias = quality_bias.clamp(0.0, 1.0);
    let cost = cost_sensitivity.clamp(0.0, 1.0);
    (bias * (1.0 - 0.55 * cost)).clamp(0.05, 0.95)
}

fn tier_rank(tier: Tier) -> i32 {
    match tier {
        Tier::Unknown => 0,
        Tier::Low => 1,
        Tier::Mid => 2,
        Tier::High => 3,
    }
}

fn quality_score(model_tier: Tier, target: Tier) -> f64 {
    let delta = (tier_rank(model_tier) - tier_rank(target)).abs();
    match delta {
        0 => 1.0,
        1 => 0.55,
        _ => 0.15,
    }
}

fn blended_price_usd(price: &Pricing) -> f64 {
    // Emphasize output cost slightly (evaluation-workload axis proxy).
    price.input_usd_per_1m + 1.5 * price.output_usd_per_1m
}

/// Score one catalog model + binding against classifier facts.
pub fn score_components(
    model: &Model,
    price: &Pricing,
    facts: &ClassificationFacts,
    quality_bias: f64,
    max_price: f64,
) -> ScoreComponents {
    let target = target_tier(facts.complexity);
    let quality = quality_score(model.tier, target);
    let raw_price = blended_price_usd(price).max(0.0);
    let price_norm = if max_price > 0.0 {
        (raw_price / max_price).clamp(0.0, 1.0)
    } else {
        0.0
    };
    // Latency proxy: cheaper / lower-tier arms treated as faster.
    let latency = 0.65 * price_norm + 0.35 * (tier_rank(model.tier) as f64 / 3.0);
    let alpha = effective_alpha(quality_bias, facts.cost_sensitivity);
    let latency_penalty = facts.latency_sensitivity.clamp(0.0, 1.0) * 0.25 * latency;
    let total = alpha * quality - (1.0 - alpha) * price_norm - latency_penalty;
    ScoreComponents {
        quality,
        price: price_norm,
        latency,
        total,
    }
}

/// Deterministic arm pick over already-filtered candidates.
///
/// # Errors
/// Returns [`HmmError::NoCandidates`] when no eligible catalog arm remains.
pub fn select_arm(
    catalog: &dyn Catalog,
    candidates: &Candidates,
    facts: &ClassificationFacts,
    quality_bias: f64,
) -> Result<ScoredArm, HmmError> {
    let preferred = candidates.preferred_provider.as_deref();

    let mut pool: Vec<(&Model, &router_core::ProviderBinding, f64)> = Vec::new();
    for id in &candidates.models {
        if candidates.hard_filter_violation(id).is_some() {
            continue;
        }
        if candidates.automatically_excludes(id) {
            continue;
        }
        let Some(model) = catalog.by_id(id) else {
            continue;
        };
        let Some(binding) = model.binding_preferring(preferred) else {
            continue;
        };
        let price = blended_price_usd(&binding.price);
        pool.push((model, binding, price));
    }

    if pool.is_empty() {
        return Err(HmmError::NoCandidates);
    }

    let max_price = pool
        .iter()
        .map(|(_, _, p)| *p)
        .fold(0.0_f64, f64::max)
        .max(1e-9);

    let mut best: Option<(ScoredArm, ScoreComponents, usize)> = None;
    for (index, (model, binding, _)) in pool.iter().enumerate() {
        let components = score_components(model, &binding.price, facts, quality_bias, max_price);
        let arm = ScoredArm {
            provider: binding.provider.clone(),
            model: model.id.clone(),
            effort: effort_for(facts.complexity),
            score: components.total,
            group: facts.complexity.as_str().to_string(),
        };
        let replace = match &best {
            None => true,
            Some((cur, _, cur_index)) => {
                if (arm.score - cur.score).abs() > 1e-12 {
                    arm.score > cur.score
                } else {
                    // Stable tie-break: earlier candidate order wins (roster position).
                    index < *cur_index
                }
            }
        };
        if replace {
            best = Some((arm, components, index));
        }
    }

    let (arm, components, _) = best.ok_or(HmmError::NoCandidates)?;
    debug!(
        model = %arm.model,
        provider = %arm.provider,
        score = arm.score,
        quality = components.quality,
        price = components.price,
        group = %arm.group,
        "hmm select_arm"
    );
    Ok(arm)
}

/// Legacy helper: first eligible candidate id (kept for callers that only need a name).
pub fn select_first_model(candidates: &Candidates) -> Result<String, HmmError> {
    candidates
        .models
        .iter()
        .find(|id| {
            candidates.hard_filter_violation(id).is_none() && !candidates.automatically_excludes(id)
        })
        .cloned()
        .ok_or(HmmError::NoCandidates)
}

fn effort_for(complexity: ComplexityTier) -> String {
    match complexity {
        ComplexityTier::Low => "low".to_string(),
        ComplexityTier::Mid => "medium".to_string(),
        ComplexityTier::High => "high".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_core::StaticCatalog;
    use std::collections::HashSet;

    fn facts(complexity: ComplexityTier, cost: f64, latency: f64) -> ClassificationFacts {
        ClassificationFacts {
            task_domain: "test".into(),
            complexity,
            cost_sensitivity: cost,
            latency_sensitivity: latency,
            confidence: 0.9,
        }
    }

    fn all_candidates() -> Candidates {
        let catalog = StaticCatalog;
        Candidates {
            models: catalog.model_ids(),
            ..Candidates::default()
        }
    }

    #[test]
    fn low_complexity_prefers_cheap_low_tier() {
        let arm = select_arm(
            &StaticCatalog,
            &all_candidates(),
            &facts(ComplexityTier::Low, 0.85, 0.7),
            0.70,
        )
        .unwrap();
        assert!(
            matches!(
                StaticCatalog.by_id(&arm.model).unwrap().tier,
                Tier::Low | Tier::Mid
            ),
            "unexpected tier for {}",
            arm.model
        );
        assert!(arm.effort == "low");
    }

    #[test]
    fn high_complexity_prefers_high_tier() {
        let arm = select_arm(
            &StaticCatalog,
            &all_candidates(),
            &facts(ComplexityTier::High, 0.1, 0.1),
            0.85,
        )
        .unwrap();
        assert_eq!(StaticCatalog.by_id(&arm.model).unwrap().tier, Tier::High);
        assert_eq!(arm.effort, "high");
    }

    #[test]
    fn respects_hard_exclusions() {
        let mut candidates = all_candidates();
        // Exclude every high-tier model; high-complexity must still pick from remainder.
        let high: Vec<_> = StaticCatalog
            .models()
            .iter()
            .filter(|m| m.tier == Tier::High)
            .map(|m| m.id.clone())
            .collect();
        candidates.excluded_models = high.iter().cloned().collect();
        candidates
            .models
            .retain(|id| !candidates.excluded_models.contains(id));

        let arm = select_arm(
            &StaticCatalog,
            &candidates,
            &facts(ComplexityTier::High, 0.1, 0.1),
            0.85,
        )
        .unwrap();
        assert!(!high.contains(&arm.model));
    }

    #[test]
    fn respects_automatic_exclusions() {
        let mut candidates = all_candidates();
        let banned = "claude-opus-4-6".to_string();
        candidates.automatic_excluded_models = HashSet::from([banned.clone()]);
        candidates.models.retain(|id| id != &banned);

        let arm = select_arm(
            &StaticCatalog,
            &candidates,
            &facts(ComplexityTier::High, 0.05, 0.05),
            0.9,
        )
        .unwrap();
        assert_ne!(arm.model, banned);
    }

    #[test]
    fn empty_candidates_error() {
        let err = select_arm(
            &StaticCatalog,
            &Candidates::default(),
            &facts(ComplexityTier::Mid, 0.5, 0.5),
            0.7,
        )
        .unwrap_err();
        assert_eq!(err, HmmError::NoCandidates);
    }

    #[test]
    fn selection_is_deterministic() {
        let candidates = all_candidates();
        let f = facts(ComplexityTier::Mid, 0.4, 0.4);
        let a = select_arm(&StaticCatalog, &candidates, &f, 0.7).unwrap();
        let b = select_arm(&StaticCatalog, &candidates, &f, 0.7).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn preferred_provider_breaks_ties_via_binding() {
        let mut candidates = all_candidates();
        candidates.preferred_provider = Some("openai".into());
        let arm = select_arm(
            &StaticCatalog,
            &candidates,
            &facts(ComplexityTier::Low, 0.8, 0.6),
            0.7,
        )
        .unwrap();
        assert_eq!(arm.provider, "openai");
    }
}

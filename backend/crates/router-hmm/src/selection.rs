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
///
/// Note for Kani: `f64` clamp/mul is supported but transcendental ops are not
/// used here; harnesses still `assume` finite inputs to avoid NaN noise.
pub fn effective_alpha(quality_bias: f64, cost_sensitivity: f64) -> f64 {
    let bias = quality_bias.clamp(0.0, 1.0);
    let cost = cost_sensitivity.clamp(0.0, 1.0);
    // CANARY: alpha can leave [0.05, 0.95] (no clamp on product).
    bias * (1.0 - 0.55 * cost)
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
            provider: binding.provider.to_string(),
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
        // Restrict to arms that expose an OpenAI binding so the preference is
        // observable (open-roster models may only bind deepinfra/openrouter).
        let mut candidates = Candidates {
            models: vec![
                "gpt-4.1-nano".into(),
                "gpt-4.1-mini".into(),
                "gpt-5-nano".into(),
                "claude-haiku-4-5".into(),
            ],
            preferred_provider: Some("openai".into()),
            ..Candidates::default()
        };
        let arm = select_arm(
            &StaticCatalog,
            &candidates,
            &facts(ComplexityTier::Low, 0.8, 0.6),
            0.7,
        )
        .unwrap();
        assert_eq!(arm.provider, "openai");
        assert!(arm.model.starts_with("gpt-"), "got {}", arm.model);

        // Without the preference, the Claude arm remains selectable via anthropic.
        candidates.preferred_provider = None;
        let arm_any = select_arm(
            &StaticCatalog,
            &candidates,
            &facts(ComplexityTier::Low, 0.8, 0.6),
            0.7,
        )
        .unwrap();
        assert!(
            arm_any.provider == "openai" || arm_any.provider == "anthropic",
            "got {}",
            arm_any.provider
        );
    }

    #[test]
    fn target_tier_maps_each_complexity_band() {
        assert_eq!(target_tier(ComplexityTier::Low), Tier::Low);
        assert_eq!(target_tier(ComplexityTier::Mid), Tier::Mid);
        assert_eq!(target_tier(ComplexityTier::High), Tier::High);
    }

    #[test]
    fn effective_alpha_clamps_and_falls_with_cost_sensitivity() {
        // Neutral bias, zero cost → bias itself (above floor).
        assert!((effective_alpha(0.70, 0.0) - 0.70).abs() < 1e-12);
        // Higher cost sensitivity lowers alpha: 0.70 * (1 - 0.55*1) = 0.315
        assert!((effective_alpha(0.70, 1.0) - 0.315).abs() < 1e-12);
        assert!(effective_alpha(0.70, 1.0) < effective_alpha(0.70, 0.0));
        // Out-of-range inputs clamp before multiply; product then hits the 0.95 ceiling.
        assert!((effective_alpha(2.0, -1.0) - 0.95).abs() < 1e-12);
        // Floor / ceiling on the product.
        assert!((effective_alpha(0.0, 1.0) - 0.05).abs() < 1e-12);
        assert!((effective_alpha(1.0, 0.0) - 0.95).abs() < 1e-12);
        // Must not collapse to the constant 1.0 mutant.
        assert!(effective_alpha(0.5, 0.5) < 0.99);
    }

    #[test]
    fn score_prefers_cheaper_when_cost_sensitive_and_quality_when_not() {
        let cheap = StaticCatalog.by_id("gpt-4.1-nano").unwrap();
        let pricey = StaticCatalog.by_id("gpt-5").unwrap();
        let cheap_price = &cheap.providers[0].price;
        let pricey_price = &pricey.providers[0].price;
        let max_price = blended_price_usd(pricey_price).max(blended_price_usd(cheap_price));

        let cost_sensitive = facts(ComplexityTier::Low, 0.95, 0.2);
        let cheap_score =
            score_components(cheap, cheap_price, &cost_sensitive, 0.55, max_price).total;
        let pricey_score =
            score_components(pricey, pricey_price, &cost_sensitive, 0.55, max_price).total;
        assert!(
            cheap_score > pricey_score,
            "cost-sensitive Low should prefer cheap ({cheap_score}) over pricey ({pricey_score})"
        );

        let quality_first = facts(ComplexityTier::High, 0.05, 0.05);
        let cheap_q = score_components(cheap, cheap_price, &quality_first, 0.9, max_price).total;
        let pricey_q = score_components(pricey, pricey_price, &quality_first, 0.9, max_price).total;
        assert!(
            pricey_q > cheap_q,
            "quality-first High should prefer high-tier ({pricey_q}) over cheap ({cheap_q})"
        );

        // Adjacent-tier quality must stay above the far-tier floor (kills deleted delta==1 arm).
        let mid = StaticCatalog.by_id("gpt-4.1").unwrap();
        let mid_components = score_components(
            mid,
            &mid.providers[0].price,
            &facts(ComplexityTier::High, 0.1, 0.1),
            0.85,
            max_price,
        );
        assert!((mid_components.quality - 0.55).abs() < 1e-12);
    }

    #[test]
    fn select_first_model_skips_hard_and_automatic_exclusions() {
        let mut candidates = Candidates {
            models: vec![
                "banned-hard".into(),
                "banned-auto".into(),
                "gpt-4.1-nano".into(),
            ],
            ..Candidates::default()
        };
        candidates.excluded_models = HashSet::from(["banned-hard".into()]);
        candidates.automatic_excluded_models = HashSet::from(["banned-auto".into()]);

        assert_eq!(select_first_model(&candidates).unwrap(), "gpt-4.1-nano");

        // If hard-filter and automatic checks were OR'd incorrectly / negated away,
        // the first banned id would leak through.
        candidates.models = vec!["banned-hard".into(), "banned-auto".into()];
        assert_eq!(
            select_first_model(&candidates).unwrap_err(),
            HmmError::NoCandidates
        );
    }

    #[test]
    fn select_arm_earlier_roster_wins_exact_score_ties() {
        // Two identical low-tier OpenAI nanos-style arms are not in catalog, so force a
        // tiny candidate list of same-tier models and assert stable first-index wins.
        let candidates = Candidates {
            models: vec!["gpt-5-nano".into(), "gpt-4.1-nano".into()],
            preferred_provider: Some("openai".into()),
            ..Candidates::default()
        };
        let arm = select_arm(
            &StaticCatalog,
            &candidates,
            &facts(ComplexityTier::Low, 0.9, 0.5),
            0.5,
        )
        .unwrap();
        // Both Low tier / similar pricing; roster order must prefer the earlier id.
        assert_eq!(arm.model, "gpt-5-nano");

        // Reverse roster: earlier index still wins when scores tie.
        let reversed = Candidates {
            models: vec!["gpt-4.1-nano".into(), "gpt-5-nano".into()],
            preferred_provider: Some("openai".into()),
            ..Candidates::default()
        };
        let arm_rev = select_arm(
            &StaticCatalog,
            &reversed,
            &facts(ComplexityTier::Low, 0.9, 0.5),
            0.5,
        )
        .unwrap();
        assert_eq!(arm_rev.model, "gpt-4.1-nano");
    }

    #[test]
    fn blended_price_orders_same_tier_arms_under_cost_pressure() {
        // Both Low tier; nano is cheaper than mini. Cost-sensitive selection must
        // pick the cheaper arm (kills blended_price / score comparison survivors).
        let nano = StaticCatalog.by_id("gpt-4.1-nano").unwrap();
        let mini = StaticCatalog.by_id("gpt-4.1-mini").unwrap();
        let nano_price = blended_price_usd(&nano.providers[0].price);
        let mini_price = blended_price_usd(&mini.providers[0].price);
        assert!(
            nano_price < mini_price,
            "fixture requires nano cheaper than mini ({nano_price} vs {mini_price})"
        );

        let candidates = Candidates {
            // Put the expensive arm first so roster order alone would pick mini.
            models: vec!["gpt-4.1-mini".into(), "gpt-4.1-nano".into()],
            preferred_provider: Some("openai".into()),
            ..Candidates::default()
        };
        let arm = select_arm(
            &StaticCatalog,
            &candidates,
            &facts(ComplexityTier::Low, 0.95, 0.2),
            0.55,
        )
        .unwrap();
        assert_eq!(arm.model, "gpt-4.1-nano");

        // Score components must also prefer cheaper under the same facts.
        let max_price = mini_price.max(nano_price);
        let facts = facts(ComplexityTier::Low, 0.95, 0.2);
        let nano_score =
            score_components(nano, &nano.providers[0].price, &facts, 0.55, max_price).total;
        let mini_score =
            score_components(mini, &mini.providers[0].price, &facts, 0.55, max_price).total;
        assert!(
            nano_score > mini_score,
            "cheaper same-tier arm must outscore ({nano_score} vs {mini_score})"
        );
    }

    #[test]
    fn effective_alpha_clamps_to_unit_interval_band() {
        assert!((0.05..=0.95).contains(&effective_alpha(-1.0, 2.0)));
        assert!((0.05..=0.95).contains(&effective_alpha(1.0, 0.0)));
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    fn effective_alpha_finite_in_band() {
        let quality_bias: f64 = kani::any();
        let cost_sensitivity: f64 = kani::any();
        kani::assume(quality_bias.is_finite());
        kani::assume(cost_sensitivity.is_finite());
        let alpha = effective_alpha(quality_bias, cost_sensitivity);
        assert!(alpha.is_finite());
        assert!((0.05..=0.95).contains(&alpha));
    }

    #[kani::proof]
    fn quality_score_discrete_range() {
        // Enumerate the closed Tier set — no f64 nondet needed.
        let model = match kani::any::<u8>() % 4 {
            0 => Tier::Unknown,
            1 => Tier::Low,
            2 => Tier::Mid,
            _ => Tier::High,
        };
        let target = match kani::any::<u8>() % 4 {
            0 => Tier::Unknown,
            1 => Tier::Low,
            2 => Tier::Mid,
            _ => Tier::High,
        };
        let q = quality_score(model, target);
        assert!(q == 1.0 || q == 0.55 || q == 0.15);
    }
}

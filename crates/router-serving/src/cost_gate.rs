//! Basic cost gate: prefer/cap cheaper eligible arms with an escalation floor.

use router_core::{
    Candidates, Catalog, Decision, Model, Pricing, RoutingMetadata, Tier,
};

use crate::types::{CostGatePolicy, TurnRequest};

/// Cost-sensitivity at or above this value caps the pool to the cheapest
/// arms that still satisfy the escalation floor (and budget, if set).
const HIGH_COST_SENSITIVITY: f64 = 0.5;

#[derive(Debug, Clone, PartialEq)]
pub struct CostGateOutcome {
    pub candidates: Candidates,
    pub applied: bool,
    /// When the gate fully resolves the turn (high sensitivity / budget cap
    /// left a single preferred arm), this decision is ready to serve.
    pub resolved: Option<Decision>,
}

/// Narrow (and optionally resolve) eligible candidates under cost policy.
pub fn apply_cost_gate(
    catalog: &dyn Catalog,
    turn: &TurnRequest,
    candidates: &Candidates,
) -> CostGateOutcome {
    let policy = &turn.cost;
    if !policy.applies() {
        return CostGateOutcome {
            candidates: candidates.clone(),
            applied: false,
            resolved: None,
        };
    }

    let preferred = turn
        .request
        .preferred_provider
        .as_deref()
        .or(candidates.preferred_provider.as_deref());

    let mut priced: Vec<PricedArm<'_>> = Vec::new();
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
        if !meets_escalation_floor(model.tier, policy.escalation_floor) {
            continue;
        }
        if turn.request.has_images && !model.capabilities.supports_images {
            continue;
        }
        if turn.request.has_tools && !model.capabilities.supports_tools {
            continue;
        }
        let Some(binding) = model.binding_preferring(preferred) else {
            continue;
        };
        if let Some(enabled) = &turn.enabled_providers {
            if !enabled.contains(&binding.provider) {
                continue;
            }
        }
        let estimate = estimate_turn_cost_micros(&binding.price, policy);
        if let Some(budget) = policy.budget_micros {
            if estimate > budget {
                continue;
            }
        }
        priced.push(PricedArm {
            model,
            provider: binding.provider.as_str(),
            cost_micros: estimate,
        });
    }

    if priced.is_empty() {
        return CostGateOutcome {
            candidates: Candidates {
                models: Vec::new(),
                excluded_models: candidates.excluded_models.clone(),
                allowed_models: candidates.allowed_models.clone(),
                automatic_excluded_models: candidates.automatic_excluded_models.clone(),
                preferred_provider: candidates.preferred_provider.clone(),
            },
            applied: true,
            resolved: None,
        };
    }

    priced.sort_by(|a, b| {
        a.cost_micros
            .cmp(&b.cost_micros)
            .then_with(|| a.model.id.cmp(&b.model.id))
    });

    let prefer_cheap = policy.cost_sensitivity >= HIGH_COST_SENSITIVITY
        || policy.budget_micros.is_some();

    let kept: Vec<PricedArm<'_>> = if prefer_cheap {
        // Cap to the cheapest cost band (exact micros match of the cheapest arm).
        let cheapest = priced[0].cost_micros;
        priced
            .into_iter()
            .filter(|arm| arm.cost_micros == cheapest)
            .collect()
    } else {
        // Floor-only (or mild sensitivity): keep all floor-eligible arms.
        priced
    };

    let models: Vec<String> = kept.iter().map(|a| a.model.id.clone()).collect();
    let resolved = if prefer_cheap {
        kept.first().map(|arm| Decision {
            provider: arm.provider.to_string(),
            model: arm.model.id.clone(),
            effort: String::new(),
            reason: cost_gate_reason(policy),
            metadata: Some(RoutingMetadata {
                strategy: Some("cost_gate".into()),
                policy_group: Some(format!("{:?}", arm.model.tier).to_ascii_lowercase()),
                paired_model: None,
                paired_provider: None,
                candidate_models: models.clone(),
            }),
        })
    } else {
        None
    };

    CostGateOutcome {
        candidates: Candidates {
            models,
            excluded_models: candidates.excluded_models.clone(),
            allowed_models: candidates.allowed_models.clone(),
            automatic_excluded_models: candidates.automatic_excluded_models.clone(),
            preferred_provider: candidates.preferred_provider.clone(),
        },
        applied: true,
        resolved,
    }
}

struct PricedArm<'a> {
    model: &'a Model,
    provider: &'a str,
    cost_micros: i64,
}

fn meets_escalation_floor(model_tier: Tier, floor: Tier) -> bool {
    match floor {
        Tier::Unknown => true,
        _ => tier_rank(model_tier) >= tier_rank(floor),
    }
}

fn tier_rank(tier: Tier) -> i32 {
    match tier {
        Tier::Unknown => 0,
        Tier::Low => 1,
        Tier::Mid => 2,
        Tier::High => 3,
    }
}

fn estimate_turn_cost_micros(price: &Pricing, policy: &CostGatePolicy) -> i64 {
    price.input_cost_micros(policy.estimated_input_tokens)
        + price.output_cost_micros(policy.estimated_output_tokens)
}

fn cost_gate_reason(policy: &CostGatePolicy) -> String {
    if policy.budget_micros.is_some() {
        "cost_gate:budget".into()
    } else if policy.escalation_floor_active() && policy.cost_sensitivity >= HIGH_COST_SENSITIVITY {
        "cost_gate:downgrade_floor".into()
    } else {
        "cost_gate:prefer_cheap".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_core::{filter_candidates, FilterRequest, Request, StaticCatalog};

    fn turn_with(cost: CostGatePolicy) -> TurnRequest {
        let catalog = StaticCatalog;
        let candidates = filter_candidates(&catalog, &FilterRequest::default());
        let mut turn = TurnRequest::new(Request {
            candidates,
            ..Request::default()
        });
        turn.cost = cost;
        turn
    }

    #[test]
    fn high_sensitivity_resolves_cheapest() {
        let turn = turn_with(CostGatePolicy {
            cost_sensitivity: 0.9,
            ..CostGatePolicy::default()
        });
        let out = apply_cost_gate(&StaticCatalog, &turn, turn.candidates());
        assert!(out.applied);
        let decided = out.resolved.expect("resolved");
        // Cheapest in static catalog is gpt-4.1-nano / gpt-5-nano at 0.10/0.40.
        assert!(
            decided.model == "gpt-4.1-nano" || decided.model == "gpt-5-nano",
            "got {}",
            decided.model
        );
    }

    #[test]
    fn escalation_floor_blocks_low_tier_downgrade() {
        let turn = turn_with(CostGatePolicy {
            cost_sensitivity: 0.95,
            escalation_floor: Tier::High,
            ..CostGatePolicy::default()
        });
        let out = apply_cost_gate(&StaticCatalog, &turn, turn.candidates());
        let decided = out.resolved.expect("resolved");
        let model = StaticCatalog.by_id(&decided.model).unwrap();
        assert_eq!(model.tier, Tier::High);
    }
}

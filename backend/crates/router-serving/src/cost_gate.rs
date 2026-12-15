//! Basic cost gate: prefer/cap cheaper eligible arms with an escalation floor.

use router_core::{
    Candidates, Catalog, Decision, Model, Pricing, RoutingMetadata, Tier, UsdMicros,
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
    // Prod-path invariant: budget never negative (structured log; never panic).
    let _ = crate::invariants::check_budget_non_negative(policy.budget_micros);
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
            if !enabled.contains(binding.provider.as_str()) {
                continue;
            }
        }
        let estimate = estimate_turn_cost(&binding.price, policy);
        if let Some(budget) = policy.budget_micros {
            if estimate > budget {
                continue;
            }
        }
        priced.push(PricedArm {
            model,
            provider: binding.provider.as_str(),
            cost: estimate,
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
        a.cost
            .cmp(&b.cost)
            .then_with(|| a.model.id.cmp(&b.model.id))
    });

    let prefer_cheap =
        policy.cost_sensitivity >= HIGH_COST_SENSITIVITY || policy.budget_micros.is_some();

    let kept: Vec<PricedArm<'_>> = if prefer_cheap {
        // Cap to the cheapest cost band (exact micros match of the cheapest arm).
        let cheapest = priced[0].cost;
        priced
            .into_iter()
            .filter(|arm| arm.cost == cheapest)
            .collect()
    } else {
        // Floor-only (or mild sensitivity): keep all floor-eligible arms.
        priced
    };

    let models: Vec<String> = kept.iter().map(|a| a.model.id.clone()).collect();
    let resolved = if prefer_cheap {
        kept.first().map(|arm| Decision {
            provider: arm.provider.into(),
            model: arm.model.id.clone().into(),
            effort: String::new(),
            reason: cost_gate_reason(policy),
            metadata: Some(RoutingMetadata {
                strategy: Some("cost_gate".into()),
                policy_group: Some(format!("{:?}", arm.model.tier).to_ascii_lowercase()),
                paired_model: None,
                paired_provider: None,
                candidate_models: models.clone(),
                classifier_predicted_label: None,
                classifier_probabilities: None,
                escalation: None,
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
    cost: UsdMicros,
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

fn estimate_turn_cost(price: &Pricing, policy: &CostGatePolicy) -> UsdMicros {
    price
        .input_cost(policy.estimated_input_tokens)
        .saturating_add(price.output_cost(policy.estimated_output_tokens))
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
    use router_core::{
        filter_candidates, Capabilities, Catalog, FilterRequest, Model, Pricing, ProviderBinding,
        Request, Source, StaticCatalog,
    };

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
        // Cheapest roster arm after open-model eligibility (upstream eb256eef)
        // is qwen3.5-flash at 0.05/0.15 — ahead of the gpt nano pair (0.10/0.40).
        assert_eq!(
            decided.model, "qwen/qwen3.5-flash-02-23",
            "expected cheapest open-roster flash model, got {}",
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

    #[test]
    fn unknown_escalation_floor_allows_low_tier_arms() {
        // Unknown floor must not apply tier_rank filtering (kills deleting the
        // Tier::Unknown => true arm, which would rank Unknown=0 and reject Low).
        let low = Model {
            id: "low-only".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 8_000,
            max_output_tokens: None,
            capabilities: Capabilities::default(),
            providers: vec![ProviderBinding::primary("openai", Pricing::new(0.01, 0.02))],
        };
        let catalog = FixedCatalog(vec![low]);
        let candidates = Candidates {
            models: vec!["low-only".into()],
            ..Candidates::default()
        };
        let mut turn = turn_with(CostGatePolicy {
            cost_sensitivity: 0.9,
            escalation_floor: Tier::Unknown,
            ..CostGatePolicy::default()
        });
        turn.request.candidates = candidates.clone();
        let out = apply_cost_gate(&catalog, &turn, &candidates);
        assert!(out.applied);
        assert_eq!(out.candidates.models, vec!["low-only".to_string()]);
        assert_eq!(
            out.resolved.as_ref().map(|d| d.model.as_str()),
            Some("low-only")
        );
    }

    #[test]
    fn budget_excludes_arms_strictly_over_cap_keeps_equal() {
        // gpt-4.1-nano @ 0.10/0.40 for 1k in + 500 out => 300 micros.
        let nano = StaticCatalog.by_id("gpt-4.1-nano").unwrap();
        let price = &nano.primary_binding().unwrap().price;
        let estimate = estimate_turn_cost(
            price,
            &CostGatePolicy {
                estimated_input_tokens: 1_000,
                estimated_output_tokens: 500,
                ..CostGatePolicy::default()
            },
        );
        assert_eq!(estimate.as_i64(), 300);

        let candidates = Candidates {
            models: vec!["gpt-4.1-nano".into(), "claude-haiku-4-5".into()],
            ..Candidates::default()
        };

        let mut turn = turn_with(CostGatePolicy {
            budget_micros: Some(estimate),
            estimated_input_tokens: 1_000,
            estimated_output_tokens: 500,
            ..CostGatePolicy::default()
        });
        turn.request.candidates = candidates.clone();
        let at_budget = apply_cost_gate(&StaticCatalog, &turn, &candidates);
        assert!(at_budget.candidates.models.contains(&"gpt-4.1-nano".into()));
        assert!(!at_budget
            .candidates
            .models
            .contains(&"claude-haiku-4-5".into()));
        assert_eq!(
            at_budget.resolved.as_ref().map(|d| d.reason.as_str()),
            Some("cost_gate:budget")
        );

        turn.cost.budget_micros = Some(UsdMicros::from_raw(estimate.as_i64() - 1));
        let over = apply_cost_gate(&StaticCatalog, &turn, &candidates);
        assert!(
            !over.candidates.models.contains(&"gpt-4.1-nano".into()),
            "estimate must be excluded when strictly greater than budget"
        );
    }

    #[test]
    fn enabled_providers_filters_bindings() {
        let candidates = Candidates {
            models: vec!["claude-haiku-4-5".into(), "gpt-4.1-nano".into()],
            ..Candidates::default()
        };
        let mut turn = turn_with(CostGatePolicy {
            cost_sensitivity: 0.9,
            ..CostGatePolicy::default()
        });
        turn.request.candidates = candidates.clone();
        turn.enabled_providers = Some(["openai".into()].into());
        let out = apply_cost_gate(&StaticCatalog, &turn, &candidates);
        assert!(out.applied);
        assert!(out.candidates.models.iter().all(|m| StaticCatalog
            .by_id(m)
            .unwrap()
            .primary_binding()
            .unwrap()
            .provider
            == "openai"));
        assert!(!out
            .candidates
            .models
            .iter()
            .any(|m| m.starts_with("claude")));
    }

    #[test]
    fn image_and_tool_requirements_drop_incapable_models() {
        let text_only = Model {
            id: "text-only".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 8_000,
            max_output_tokens: None,
            capabilities: Capabilities {
                supports_images: false,
                supports_tools: false,
                ..Capabilities::default()
            },
            providers: vec![ProviderBinding::primary("openai", Pricing::new(0.01, 0.02))],
        };
        let vision = Model {
            id: "vision-ok".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 8_000,
            max_output_tokens: None,
            capabilities: Capabilities {
                supports_images: true,
                supports_tools: true,
                ..Capabilities::default()
            },
            providers: vec![ProviderBinding::primary("openai", Pricing::new(0.50, 1.00))],
        };
        let catalog = FixedCatalog(vec![text_only, vision]);
        let candidates = Candidates {
            models: vec!["text-only".into(), "vision-ok".into()],
            ..Candidates::default()
        };

        let mut images = turn_with(CostGatePolicy {
            cost_sensitivity: 0.9,
            ..CostGatePolicy::default()
        });
        images.request.candidates = candidates.clone();
        images.request.has_images = true;
        let out_images = apply_cost_gate(&catalog, &images, &candidates);
        assert_eq!(out_images.candidates.models, vec!["vision-ok".to_string()]);

        let mut tools = turn_with(CostGatePolicy {
            cost_sensitivity: 0.9,
            ..CostGatePolicy::default()
        });
        tools.request.candidates = candidates.clone();
        tools.request.has_tools = true;
        let out_tools = apply_cost_gate(&catalog, &tools, &candidates);
        assert_eq!(out_tools.candidates.models, vec!["vision-ok".to_string()]);
    }

    #[test]
    fn cost_gate_reason_distinguishes_budget_floor_and_prefer() {
        let budget = CostGatePolicy {
            budget_micros: Some(UsdMicros::from_raw(1_000)),
            cost_sensitivity: 0.9,
            escalation_floor: Tier::Mid,
            ..CostGatePolicy::default()
        };
        assert_eq!(cost_gate_reason(&budget), "cost_gate:budget");

        let floor = CostGatePolicy {
            cost_sensitivity: 0.9,
            escalation_floor: Tier::Mid,
            ..CostGatePolicy::default()
        };
        assert_eq!(cost_gate_reason(&floor), "cost_gate:downgrade_floor");

        let prefer = CostGatePolicy {
            cost_sensitivity: 0.9,
            ..CostGatePolicy::default()
        };
        assert_eq!(cost_gate_reason(&prefer), "cost_gate:prefer_cheap");
    }

    struct FixedCatalog(Vec<Model>);

    impl Catalog for FixedCatalog {
        fn models(&self) -> &[Model] {
            &self.0
        }
    }
}

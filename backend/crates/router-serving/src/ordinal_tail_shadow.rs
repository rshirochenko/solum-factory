//! Ordinal tail probability shadow (upstream `routingpolicy.OrdinalTailShadow`).
//!
//! Shadow-only: never changes the served model. Persist the JSON payload on
//! `router.model_router_request_telemetry.ordinal_tail_shadow` for offline eval.

use std::collections::BTreeMap;

use router_core::{Decision, Tier};
use serde::{Deserialize, Serialize};

/// Four-band ordinal ranks matching upstream escalation groups.
const ORDINAL_LABELS: [&str; 4] = ["low", "medium", "high", "maximum"];

/// Counterfactual ordinal-tail observation for a stay-pin vs fresh decision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct OrdinalTailShadow {
    pub computed: bool,
    pub pin_policy_group: String,
    pub candidate_policy_group: String,
    pub classifier_predicted_label: String,
    pub classifier_candidate_group_mismatch: bool,
    pub upper_tail_prob: f64,
    pub lower_tail_computed: bool,
    pub candidate_lower_tail_prob: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OrdinalTailShadowJson {
    pin_policy_group: String,
    candidate_policy_group: String,
    classifier_predicted_label: String,
    classifier_candidate_group_mismatch: bool,
    upper_tail_prob: f64,
    candidate_lower_tail_computed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    candidate_lower_tail_prob: Option<f64>,
}

impl OrdinalTailShadow {
    /// Serialize the shadow for Postgres JSONB (None when not computed).
    pub fn json_value(&self) -> Option<serde_json::Value> {
        if !self.computed {
            return None;
        }
        let payload = OrdinalTailShadowJson {
            pin_policy_group: self.pin_policy_group.clone(),
            candidate_policy_group: self.candidate_policy_group.clone(),
            classifier_predicted_label: self.classifier_predicted_label.clone(),
            classifier_candidate_group_mismatch: self.classifier_candidate_group_mismatch,
            upper_tail_prob: self.upper_tail_prob,
            candidate_lower_tail_computed: self.lower_tail_computed,
            candidate_lower_tail_prob: self
                .lower_tail_computed
                .then_some(self.candidate_lower_tail_prob),
        };
        serde_json::to_value(payload).ok()
    }
}

/// Normalize policy / classifier labels onto the ordinal ladder.
pub fn normalize_ordinal_group(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "fast" | "explore" | "low" => Some("low"),
        "balanced" | "medium" | "mid" => Some("medium"),
        "high" => Some("high"),
        "maximum" | "max" => Some("maximum"),
        _ => None,
    }
}

fn ordinal_rank(group: &str) -> Option<usize> {
    ORDINAL_LABELS.iter().position(|label| *label == group)
}

fn clamp_unit(v: f64) -> f64 {
    v.clamp(0.0, 1.0)
}

fn sum_tail_above(mass_by_rank: [f64; 4], rank: usize) -> f64 {
    let mut total = 0.0;
    for mass in mass_by_rank.iter().skip(rank + 1) {
        total += mass;
    }
    clamp_unit(total)
}

fn sum_tail_up_to(mass_by_rank: [f64; 4], rank: usize) -> f64 {
    let mut total = 0.0;
    for mass in mass_by_rank.iter().take(rank + 1) {
        total += mass;
    }
    clamp_unit(total)
}

fn ordinal_mass_by_rank(probs: &BTreeMap<String, f64>) -> Option<[f64; 4]> {
    if probs.is_empty() {
        return None;
    }
    let mut mass_by_rank = [0.0_f64; 4];
    let mut total_mass = 0.0;
    for (raw_label, &p) in probs {
        if !p.is_finite() || !(0.0..=1.0).contains(&p) {
            return None;
        }
        let group = normalize_ordinal_group(raw_label)?;
        let rank = ordinal_rank(group)?;
        mass_by_rank[rank] += p;
        total_mass += p;
    }
    if total_mass <= 0.0 || (total_mass - 1.0).abs() > 1e-5 {
        return None;
    }
    for mass in &mut mass_by_rank {
        *mass /= total_mass;
    }
    Some(mass_by_rank)
}

fn decision_policy_group(fresh: &Decision) -> String {
    fresh
        .metadata
        .as_ref()
        .and_then(|m| m.policy_group.clone())
        .unwrap_or_default()
}

/// Compute the ordinal-tail shadow for a stay pin versus a fresh strategy decision.
///
/// Returns an empty (non-computed) shadow when inputs are incomplete or invalid —
/// matching upstream fail-closed behaviour (`ordinal_tail_shadow IS NULL`).
pub fn compute_ordinal_tail_shadow(
    stay_pin_model: &str,
    pin_policy_group: &str,
    fresh: &Decision,
) -> OrdinalTailShadow {
    if stay_pin_model.trim().is_empty() {
        return OrdinalTailShadow::default();
    }
    let Some(meta) = fresh.metadata.as_ref() else {
        return OrdinalTailShadow::default();
    };
    let Some(pin_group) = normalize_ordinal_group(pin_policy_group) else {
        return OrdinalTailShadow::default();
    };
    let Some(pin_rank) = ordinal_rank(pin_group) else {
        return OrdinalTailShadow::default();
    };
    let Some(probs) = meta.classifier_probabilities.as_ref() else {
        return OrdinalTailShadow::default();
    };
    let Some(mass_by_rank) = ordinal_mass_by_rank(probs) else {
        return OrdinalTailShadow::default();
    };

    let upper_tail = sum_tail_above(mass_by_rank, pin_rank);
    let cand_raw = decision_policy_group(fresh);
    let cand_group = normalize_ordinal_group(&cand_raw).unwrap_or("");
    let cand_rank = ordinal_rank(cand_group);
    let predicted_raw = meta.classifier_predicted_label.clone().unwrap_or_default();
    let predicted_group = normalize_ordinal_group(&predicted_raw).unwrap_or("");
    let mismatch =
        !cand_group.is_empty() && !predicted_group.is_empty() && cand_group != predicted_group;
    let lower_computed = cand_rank.is_some_and(|r| r < pin_rank);
    let lower_tail = if lower_computed {
        sum_tail_up_to(mass_by_rank, cand_rank.unwrap_or(0))
    } else {
        0.0
    };

    OrdinalTailShadow {
        computed: true,
        pin_policy_group: pin_group.to_string(),
        candidate_policy_group: cand_group.to_string(),
        classifier_predicted_label: predicted_group.to_string(),
        classifier_candidate_group_mismatch: mismatch,
        upper_tail_prob: upper_tail,
        lower_tail_computed: lower_computed,
        candidate_lower_tail_prob: lower_tail,
    }
}

/// Map a catalog [`Tier`] onto an ordinal policy-group label.
///
/// [`Tier::Unknown`] returns `None` so callers fail closed instead of
/// understating pin rank as `low`.
pub fn tier_to_ordinal_group(tier: Tier) -> Option<&'static str> {
    match tier {
        Tier::Unknown => None,
        Tier::Low => Some("low"),
        Tier::Mid => Some("medium"),
        Tier::High => Some("high"),
    }
}

/// JSON payload for a fresh decision's ordinal-tail self-shadow (served tier).
///
/// Used on HTTP paths that do not run [`crate::TurnRouter`]: pin group = decision
/// `policy_group`, stay model = decision model. Upper tail is mass above the
/// served band — shadow-only, never changes serve.
pub fn shadow_json_for_decision(fresh: &Decision) -> Option<serde_json::Value> {
    let group = fresh
        .metadata
        .as_ref()
        .and_then(|m| m.policy_group.as_deref())
        .filter(|g| !g.is_empty())?;
    let shadow = compute_ordinal_tail_shadow(&fresh.model, group, fresh);
    shadow.json_value()
}

/// JSON payload for stay-pin vs fresh decision shadow.
pub fn shadow_json_for_stay(
    stay_model: &str,
    stay_policy_group: &str,
    fresh: &Decision,
) -> Option<serde_json::Value> {
    let shadow = compute_ordinal_tail_shadow(stay_model, stay_policy_group, fresh);
    shadow.json_value()
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_core::RoutingMetadata;
    use std::collections::BTreeMap;

    fn probs(low: f64, medium: f64, high: f64, maximum: f64) -> BTreeMap<String, f64> {
        BTreeMap::from([
            ("low".into(), low),
            ("medium".into(), medium),
            ("high".into(), high),
            ("maximum".into(), maximum),
        ])
    }

    fn fresh_decision(
        policy_group: &str,
        predicted: &str,
        probs: BTreeMap<String, f64>,
    ) -> Decision {
        Decision {
            provider: "anthropic".into(),
            model: "claude-sonnet-4-5".into(),
            effort: String::new(),
            reason: "test".into(),
            metadata: Some(RoutingMetadata {
                strategy: Some("hmm".into()),
                policy_group: Some(policy_group.into()),
                paired_model: None,
                paired_provider: None,
                candidate_models: vec![],
                classifier_predicted_label: Some(predicted.into()),
                classifier_probabilities: Some(probs),
                escalation: None,
            }),
        }
    }

    #[test]
    fn computes_upper_tail_for_medium_pin_vs_high_fresh() {
        let fresh = fresh_decision("high", "high", probs(0.05, 0.25, 0.45, 0.25));
        let shadow = compute_ordinal_tail_shadow("claude-sonnet-4-5", "medium", &fresh);
        assert!(shadow.computed);
        assert_eq!(shadow.pin_policy_group, "medium");
        assert_eq!(shadow.candidate_policy_group, "high");
        assert_eq!(shadow.classifier_predicted_label, "high");
        assert!(!shadow.classifier_candidate_group_mismatch);
        assert!((shadow.upper_tail_prob - 0.70).abs() < 1e-12);
        assert!(!shadow.lower_tail_computed);
    }

    #[test]
    fn computes_lower_tail_when_candidate_below_pin() {
        let fresh = fresh_decision("medium", "low", probs(0.40, 0.35, 0.20, 0.05));
        let shadow = compute_ordinal_tail_shadow("claude-sonnet-4-5", "high", &fresh);
        assert!(shadow.computed);
        assert!(shadow.lower_tail_computed);
        assert!((shadow.candidate_lower_tail_prob - 0.75).abs() < 1e-12);
        assert!(shadow.classifier_candidate_group_mismatch);
    }

    #[test]
    fn aliases_fast_and_balanced_groups() {
        let fresh = fresh_decision("balanced", "explore", probs(0.10, 0.20, 0.30, 0.40));
        let shadow = compute_ordinal_tail_shadow("claude-sonnet-4-5", "fast", &fresh);
        assert!(shadow.computed);
        assert_eq!(shadow.pin_policy_group, "low");
        assert_eq!(shadow.candidate_policy_group, "medium");
        assert_eq!(shadow.classifier_predicted_label, "low");
        assert!(shadow.classifier_candidate_group_mismatch);
    }

    #[test]
    fn rejects_invalid_probability_mass() {
        let fresh = fresh_decision("high", "high", probs(0.25, 0.25, 0.0, 0.0));
        let shadow = compute_ordinal_tail_shadow("claude-sonnet-4-5", "medium", &fresh);
        assert!(!shadow.computed);
    }

    #[test]
    fn rejects_empty_stay_pin_model() {
        let fresh = fresh_decision("high", "high", probs(0.25, 0.25, 0.25, 0.25));
        let shadow = compute_ordinal_tail_shadow("", "medium", &fresh);
        assert!(!shadow.computed);
    }

    #[test]
    fn json_omits_lower_tail_when_not_computed() {
        let fresh = fresh_decision("high", "high", probs(0.05, 0.25, 0.45, 0.25));
        let shadow = compute_ordinal_tail_shadow("claude-sonnet-4-5", "medium", &fresh);
        let value = shadow.json_value().expect("json");
        assert!(value.get("candidate_lower_tail_prob").is_none());
        assert_eq!(value["candidate_lower_tail_computed"], false);
        assert_eq!(value["pin_policy_group"], "medium");
    }

    #[test]
    fn rejects_out_of_range_probability_mass() {
        // Total stays ~1.0 so the range check (not the mass-sum check) must reject.
        // Distinguishes `!finite || !in_range` from `!finite && !in_range`.
        let neg = BTreeMap::from([
            ("low".into(), -0.1),
            ("medium".into(), 0.4),
            ("high".into(), 0.4),
            ("maximum".into(), 0.3),
        ]);
        let total: f64 = neg.values().sum();
        assert!((total - 1.0).abs() < 1e-12);
        let fresh = fresh_decision("high", "high", neg);
        let shadow = compute_ordinal_tail_shadow("claude-sonnet-4-5", "medium", &fresh);
        assert!(!shadow.computed);

        let over = BTreeMap::from([
            ("low".into(), 1.1),
            ("medium".into(), 0.0),
            ("high".into(), 0.0),
            ("maximum".into(), -0.1),
        ]);
        let total: f64 = over.values().sum();
        assert!((total - 1.0).abs() < 1e-12);
        let fresh = fresh_decision("high", "high", over);
        let shadow = compute_ordinal_tail_shadow("claude-sonnet-4-5", "medium", &fresh);
        assert!(!shadow.computed);
    }

    #[test]
    fn accepts_total_mass_inside_one_e_minus_five_slack() {
        // Stay strictly inside the slack band (IEEE leaves no representable
        // total where abs(total-1) == 1e-5 exactly after subtraction).
        let probs = BTreeMap::from([
            ("low".into(), 0.1),
            ("medium".into(), 0.2),
            ("high".into(), 0.3),
            ("maximum".into(), 0.399995),
        ]);
        let total: f64 = probs.values().sum();
        assert!((total - 1.0).abs() < 1e-5);
        assert!((total - 1.0).abs() > 0.0);
        let fresh = fresh_decision("high", "high", probs);
        let shadow = compute_ordinal_tail_shadow("claude-sonnet-4-5", "medium", &fresh);
        assert!(shadow.computed);
    }

    #[test]
    fn rejects_total_mass_beyond_one_e_minus_five_slack() {
        let probs = BTreeMap::from([
            ("low".into(), 0.1),
            ("medium".into(), 0.2),
            ("high".into(), 0.3),
            ("maximum".into(), 0.39997),
        ]);
        let total: f64 = probs.values().sum();
        assert!((total - 1.0).abs() > 1e-5);
        let fresh = fresh_decision("high", "high", probs);
        let shadow = compute_ordinal_tail_shadow("claude-sonnet-4-5", "medium", &fresh);
        assert!(!shadow.computed);
    }

    #[test]
    fn normalized_upper_tail_when_mass_slightly_over_one() {
        let extra = 5e-6;
        let low = 0.05_f64;
        let medium = 0.25;
        let high = 0.45;
        let maximum = 1.0 + extra - low - medium - high;
        let total = low + medium + high + maximum;
        assert!((total - (1.0 + extra)).abs() < 1e-18);
        let fresh = fresh_decision(
            "high",
            "high",
            BTreeMap::from([
                ("low".into(), low),
                ("medium".into(), medium),
                ("high".into(), high),
                ("maximum".into(), maximum),
            ]),
        );
        let shadow = compute_ordinal_tail_shadow("claude-sonnet-4-5", "medium", &fresh);
        assert!(shadow.computed);
        let expected_upper = (high + maximum) / total;
        assert!(
            (shadow.upper_tail_prob - expected_upper).abs() < 1e-12,
            "normalization must divide each band mass by total_mass (not multiply)"
        );
        assert!(
            (shadow.upper_tail_prob - 0.70).abs() > 1e-6,
            "unnormalized 0.70 would miss /= total_mass"
        );
    }

    #[test]
    fn lower_tail_not_computed_when_candidate_rank_equals_pin() {
        let fresh = fresh_decision("medium", "medium", probs(0.10, 0.50, 0.30, 0.10));
        let shadow = compute_ordinal_tail_shadow("claude-sonnet-4-5", "medium", &fresh);
        assert!(shadow.computed);
        assert!(!shadow.lower_tail_computed);
    }

    #[test]
    fn tier_to_ordinal_group_maps_catalog_tiers() {
        assert_eq!(tier_to_ordinal_group(Tier::Unknown), None);
        assert_eq!(tier_to_ordinal_group(Tier::Low), Some("low"));
        assert_eq!(tier_to_ordinal_group(Tier::Mid), Some("medium"));
        assert_eq!(tier_to_ordinal_group(Tier::High), Some("high"));
    }

    #[test]
    fn shadow_json_for_decision_some_when_valid() {
        let fresh = fresh_decision("high", "high", probs(0.05, 0.25, 0.45, 0.25));
        let json = shadow_json_for_decision(&fresh).expect("shadow json");
        assert_eq!(json["pin_policy_group"], "high");
        assert_eq!(json["candidate_policy_group"], "high");
    }

    #[test]
    fn shadow_json_for_decision_none_when_policy_group_empty() {
        let fresh = fresh_decision("", "high", probs(0.05, 0.25, 0.45, 0.25));
        assert!(shadow_json_for_decision(&fresh).is_none());
    }

    #[test]
    fn shadow_json_for_stay_some_when_valid() {
        let fresh = fresh_decision("high", "high", probs(0.05, 0.25, 0.45, 0.25));
        let json = shadow_json_for_stay("claude-sonnet-4-5", "medium", &fresh).expect("json");
        assert_eq!(json["pin_policy_group"], "medium");
        assert_eq!(json["candidate_policy_group"], "high");
    }
}

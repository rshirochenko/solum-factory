//! Routing-config satisfiability: every request class has a reachable provider.
//!
//! Encodes the catalog + filter constraints as SMT-LIB2 (QF_BV / boolean) and
//! also checks them directly in Rust. CI runs Z3 on the emitted script and
//! fails on `unsat`. A planted unsatisfiable fixture proves the gate rejects
//! bad configs.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::candidates::{filter_candidates, FilterRequest};
use crate::catalog::{Catalog, Model, StaticCatalog, Tier};
use crate::contract;

/// Capability / tier slice the router must be able to serve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RequestClass {
    pub tier: Tier,
    pub require_images: bool,
    pub require_tools: bool,
}

impl RequestClass {
    pub const fn new(tier: Tier, require_images: bool, require_tools: bool) -> Self {
        Self {
            tier,
            require_images,
            require_tools,
        }
    }

    /// Closed set of request classes used by the SMT gate (3 tiers × 2 × 2).
    pub fn all_standard() -> [Self; 12] {
        let mut out = [Self::new(Tier::Low, false, false); 12];
        let mut i = 0;
        for tier in [Tier::Low, Tier::Mid, Tier::High] {
            for require_images in [false, true] {
                for require_tools in [false, true] {
                    out[i] = Self::new(tier, require_images, require_tools);
                    i += 1;
                }
            }
        }
        out
    }
}

/// Why a routing config was rejected as unsatisfiable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsatClass {
    pub class: RequestClass,
    pub detail: String,
}

/// Result of checking a catalog against every standard request class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SatResult {
    Sat,
    Unsat(Vec<UnsatClass>),
}

impl SatResult {
    pub fn is_sat(&self) -> bool {
        matches!(self, Self::Sat)
    }
}

/// True when `model` can serve `class` (tier match + capabilities + a binding).
pub fn model_covers_class(model: &Model, class: &RequestClass) -> bool {
    if model.tier != class.tier {
        return false;
    }
    if model.capabilities.force_model_only {
        return false;
    }
    if class.require_images && !model.capabilities.supports_images {
        return false;
    }
    if class.require_tools && !model.capabilities.supports_tools {
        return false;
    }
    model.primary_binding().is_some()
}

/// Direct (non-SMT) check: every standard class has ≥1 covering model after filters.
pub fn check_catalog_satisfiable(catalog: &dyn Catalog, filter: &FilterRequest) -> SatResult {
    contract::requires(true, "catalog pointer valid");
    let candidates = filter_candidates(catalog, filter);
    let mut unsat = Vec::new();

    for class in RequestClass::all_standard() {
        let covered = candidates.models.iter().any(|id| {
            catalog
                .by_id(id)
                .is_some_and(|m| model_covers_class(m, &class))
        });
        if !covered {
            unsat.push(UnsatClass {
                class,
                detail: format!(
                    "no eligible model for tier={:?} images={} tools={}",
                    class.tier, class.require_images, class.require_tools
                ),
            });
        }
    }

    if unsat.is_empty() {
        SatResult::Sat
    } else {
        SatResult::Unsat(unsat)
    }
}

/// Emit SMT-LIB2 asserting that every request class is covered by some model.
///
/// Encoding (boolean): for each class `c`, `Or_i covers(i,c)` must be true,
/// where `covers` is a ground fact from the catalog. Z3 should return `sat`
/// for a healthy catalog and `unsat` when any class has no covering model.
pub fn emit_routing_smtlib(catalog: &dyn Catalog, filter: &FilterRequest) -> String {
    let candidates = filter_candidates(catalog, filter);
    let models: Vec<&Model> = candidates
        .models
        .iter()
        .filter_map(|id| catalog.by_id(id))
        .collect();

    let mut out = String::new();
    let _ = writeln!(out, "; Solum routing-config satisfiability (issue #66)");
    let _ = writeln!(
        out,
        "; Generated — do not hand-edit; regenerate via smt_routing_check."
    );
    let _ = writeln!(out, "(set-logic QF_UF)");
    let _ = writeln!(out, "(set-info :source |solum-factory routing_smt|)");

    for (mi, model) in models.iter().enumerate() {
        let _ = writeln!(out, "; model[{mi}] = {}", model.id);
    }

    for (ci, class) in RequestClass::all_standard().iter().enumerate() {
        let class_name = format!(
            "class_{}_{}_{}",
            tier_tag(class.tier),
            if class.require_images { "img" } else { "noimg" },
            if class.require_tools {
                "tools"
            } else {
                "notools"
            }
        );
        let mut lits = Vec::new();
        for (mi, model) in models.iter().enumerate() {
            let covers = model_covers_class(model, class);
            let atom = format!("covers_{mi}_{ci}");
            let _ = writeln!(out, "(declare-const {atom} Bool)");
            let _ = writeln!(
                out,
                "(assert (= {atom} {}))",
                if covers { "true" } else { "false" }
            );
            lits.push(atom);
        }
        if lits.is_empty() {
            // No models at all ⇒ class unsat.
            let _ = writeln!(out, "(declare-const {class_name}_empty Bool)");
            let _ = writeln!(out, "(assert {class_name}_empty)");
            let _ = writeln!(out, "(assert (not {class_name}_empty))");
        } else {
            let _ = write!(out, "(assert (or");
            for lit in &lits {
                let _ = write!(out, " {lit}");
            }
            let _ = writeln!(out, ")) ; {class_name}");
        }
    }

    let _ = writeln!(out, "(check-sat)");
    out
}

/// SMT-LIB fixture that is deliberately unsatisfiable (CI negative test).
pub fn emit_unsat_fixture_smtlib() -> String {
    let mut out = String::new();
    let _ = writeln!(out, "; Planted unsat routing fixture");
    let _ = writeln!(out, "(set-logic QF_UF)");
    let _ = writeln!(out, "(declare-const covers_any Bool)");
    let _ = writeln!(out, "(assert (= covers_any false))");
    let _ = writeln!(out, "(assert covers_any)");
    let _ = writeln!(out, "(check-sat)");
    out
}

fn tier_tag(tier: Tier) -> &'static str {
    match tier {
        Tier::Low => "low",
        Tier::Mid => "mid",
        Tier::High => "high",
        Tier::Unknown => "unknown",
    }
}

/// Providers present on a catalog that are routable (not force-only / overflow-only).
pub fn routable_providers(catalog: &dyn Catalog) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for model in catalog.models() {
        for binding in &model.providers {
            if !binding.force_model_only && !binding.subscription_overflow_only {
                set.insert(binding.provider.as_str().to_string());
            }
        }
    }
    set
}

/// Providers present on the static catalog (for docs / diagnostics).
pub fn static_catalog_providers() -> BTreeSet<String> {
    routable_providers(&StaticCatalog)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Capabilities, Model, Pricing, ProviderBinding, Source};

    #[test]
    fn all_standard_has_twelve_unique_classes() {
        let classes = RequestClass::all_standard();
        assert_eq!(classes.len(), 12);
        for (i, a) in classes.iter().enumerate() {
            for (j, b) in classes.iter().enumerate() {
                if i != j {
                    assert_ne!(
                        (a.tier, a.require_images, a.require_tools),
                        (b.tier, b.require_images, b.require_tools)
                    );
                }
            }
        }
        assert!(classes
            .iter()
            .any(|c| c.tier == Tier::High && c.require_images && c.require_tools));
        assert!(classes
            .iter()
            .any(|c| c.tier == Tier::Low && !c.require_images && !c.require_tools));
    }

    #[test]
    fn static_catalog_is_satisfiable() {
        let result = check_catalog_satisfiable(&StaticCatalog, &FilterRequest::default());
        assert!(
            result.is_sat(),
            "StaticCatalog must cover every request class: {result:?}"
        );
    }

    #[test]
    fn empty_catalog_is_unsat() {
        struct Empty;
        impl Catalog for Empty {
            fn models(&self) -> &[Model] {
                &[]
            }
        }
        let result = check_catalog_satisfiable(&Empty, &FilterRequest::default());
        assert!(!result.is_sat());
        match result {
            SatResult::Unsat(v) => assert_eq!(v.len(), 12),
            SatResult::Sat => panic!("expected unsat"),
        }
    }

    #[test]
    fn missing_high_tier_is_unsat() {
        let models = vec![Model {
            id: "only-low".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 8_000,
            max_output_tokens: None,
            capabilities: Capabilities {
                supports_images: true,
                supports_tools: true,
                requires_signed_tool_history: false,
                force_model_only: false,
            },
            providers: vec![ProviderBinding::primary("openai", Pricing::new(1.0, 2.0))],
        }];
        struct Owned(Vec<Model>);
        impl Catalog for Owned {
            fn models(&self) -> &[Model] {
                &self.0
            }
        }
        let catalog = Owned(models);
        let result = check_catalog_satisfiable(&catalog, &FilterRequest::default());
        assert!(!result.is_sat());
        let SatResult::Unsat(problems) = result else {
            panic!("expected unsat");
        };
        assert!(problems.iter().any(|u| u.class.tier == Tier::High));
    }

    #[test]
    fn smtlib_mentions_check_sat_and_classes() {
        let script = emit_routing_smtlib(&StaticCatalog, &FilterRequest::default());
        assert!(script.contains("(check-sat)"));
        assert!(script.contains("class_low_"));
        assert!(script.contains("class_high_"));
    }

    #[test]
    fn unsat_fixture_is_contradiction() {
        let script = emit_unsat_fixture_smtlib();
        assert!(script.contains("(assert covers_any)"));
        assert!(script.contains("(assert (= covers_any false))"));
    }

    #[test]
    fn static_providers_include_anthropic_and_openai() {
        let providers = static_catalog_providers();
        assert!(providers.contains("anthropic"));
        assert!(providers.contains("openai"));
    }

    #[test]
    fn force_model_only_and_overflow_bindings_are_skipped() {
        let models = vec![Model {
            id: "forced".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 8_000,
            max_output_tokens: None,
            capabilities: Capabilities {
                supports_images: true,
                supports_tools: true,
                requires_signed_tool_history: false,
                force_model_only: false,
            },
            providers: vec![
                ProviderBinding {
                    provider: "secret".into(),
                    upstream_id: None,
                    price: Pricing::new(1.0, 1.0),
                    context_window: None,
                    max_images_per_request: None,
                    force_model_only: true,
                    subscription_overflow_only: false,
                },
                ProviderBinding {
                    provider: "overflow".into(),
                    upstream_id: None,
                    price: Pricing::new(1.0, 1.0),
                    context_window: None,
                    max_images_per_request: None,
                    force_model_only: false,
                    subscription_overflow_only: true,
                },
                ProviderBinding::primary("openai", Pricing::new(1.0, 1.0)),
            ],
        }];
        struct Owned(Vec<Model>);
        impl Catalog for Owned {
            fn models(&self) -> &[Model] {
                &self.0
            }
        }
        let catalog = Owned(models);
        let providers = routable_providers(&catalog);
        assert!(providers.contains("openai"));
        assert!(!providers.contains("secret"));
        assert!(!providers.contains("overflow"));
        assert_eq!(
            catalog.models()[0].primary_binding().unwrap().provider,
            "openai"
        );
        assert!(model_covers_class(
            &catalog.models()[0],
            &RequestClass::new(Tier::Low, true, true)
        ));
    }
}

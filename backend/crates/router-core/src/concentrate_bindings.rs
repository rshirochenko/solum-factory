//! Concentrate provider bindings layered onto catalog models.
//!
//! Mirrors upstream `internal/router/catalog/concentrate_bindings.go` (Solum
//! subset). Skip OTEL pricing exporters; catalog / roster eligibility only.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::catalog::{LongContextPricing, Model, Pricing, ProviderBinding};

/// OpenAI-compatible Concentrate provider id (DB allowlist).
pub const PROVIDER_CONCENTRATE: &str = "concentrate";

/// Xiaomi MiMo v2.6 Pro catalog id (upstream `ModelMiMoV26Pro`).
pub const MODEL_MIMO_V26_PRO: &str = "xiaomi/mimo-v2.6-pro";

fn concentrate(upstream_id: &str, input: f64, output: f64, cache_read: f64) -> ProviderBinding {
    ProviderBinding::primary(
        PROVIDER_CONCENTRATE,
        Pricing::new(input, output).with_cache_read(cache_read),
    )
    .with_upstream(upstream_id)
}

fn concentrate_long_context(
    upstream_id: &str,
    input: f64,
    output: f64,
    cache_read: f64,
    long: LongContextPricing,
) -> ProviderBinding {
    ProviderBinding::primary(
        PROVIDER_CONCENTRATE,
        Pricing::new(input, output)
            .with_cache_read(cache_read)
            .with_long_context(long),
    )
    .with_upstream(upstream_id)
}

fn concentrate_bindings_table() -> &'static HashMap<&'static str, Vec<ProviderBinding>> {
    static TABLE: OnceLock<HashMap<&'static str, Vec<ProviderBinding>>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut m = HashMap::new();

        // Closed Anthropic / OpenAI arms present in the Solum static catalog.
        m.insert(
            "claude-haiku-4-5",
            vec![concentrate("claude-haiku-4-5", 1.00, 5.00, 0.10)],
        );
        m.insert(
            "claude-haiku-5-5",
            vec![concentrate_long_context(
                "claude-haiku-5-5",
                0.10,
                0.50,
                0.10,
                LongContextPricing {
                    threshold_tokens: 100_000,
                    input_usd_per_1m: 0.50,
                    output_usd_per_1m: 2.50,
                    cache_write_multiplier: 1.25,
                    cache_read_multiplier: 0.10,
                },
            )],
        );
        m.insert(
            "claude-sonnet-4-5",
            vec![concentrate("claude-sonnet-4-5", 3.00, 15.00, 0.10)],
        );
        m.insert(
            "claude-sonnet-4-6",
            vec![concentrate("claude-sonnet-4-6", 3.00, 15.00, 0.10)],
        );
        m.insert(
            "claude-opus-4-5",
            vec![concentrate("claude-opus-4-5", 5.00, 25.00, 0.10)],
        );
        m.insert(
            "claude-opus-4-6",
            vec![concentrate("claude-opus-4-6", 5.00, 25.00, 0.10)],
        );
        m.insert(
            "gpt-4.1-mini",
            vec![concentrate("gpt-4.1-mini", 0.40, 1.60, 0.25)],
        );
        m.insert("gpt-4.1", vec![concentrate("gpt-4.1", 2.00, 8.00, 0.25)]);
        m.insert(
            "gpt-4.1-nano",
            vec![concentrate("gpt-4.1-nano", 0.10, 0.40, 0.25)],
        );
        m.insert(
            "gpt-4o-mini",
            vec![concentrate("gpt-4o-mini", 0.15, 0.60, 0.50)],
        );
        m.insert("gpt-4o", vec![concentrate("gpt-4o", 2.50, 10.00, 0.50)]);
        m.insert(
            "gpt-5-nano",
            vec![concentrate("gpt-5-nano", 0.10, 0.40, 0.10)],
        );
        m.insert(
            "gpt-5-mini",
            vec![concentrate("gpt-5-mini", 0.50, 2.00, 0.10)],
        );
        m.insert("gpt-5", vec![concentrate("gpt-5", 2.50, 10.00, 0.10)]);

        // Open-model roster eligibility (upstream eb256eef / #3276).
        m.insert(
            "deepseek/deepseek-v4.1-flash-1017",
            vec![concentrate(
                "deepseek-v4-1-flash-1017",
                0.30,
                1.20,
                0.006 / 0.30,
            )],
        );
        m.insert(
            "inclusionai/ling-3.2-flash",
            vec![concentrate("ling-3.2-flash", 0.30, 0.90, 0.20)],
        );
        m.insert(
            MODEL_MIMO_V26_PRO,
            vec![concentrate("mimo-v2.6-pro", 0.435, 0.87, 0.0036 / 0.435)],
        );
        m.insert(
            "moonshotai/kimi-k3.1",
            vec![concentrate("kimi-k3-1-pro", 2.00, 10.00, 0.10)],
        );
        m.insert(
            "qwen/qwen3.8-flash",
            vec![concentrate("qwen3.8-flash", 0.113, 0.382, 0.014 / 0.113)],
        );
        m.insert(
            "qwen/qwen3.8-max",
            vec![concentrate("qwen3.8-max", 2.00, 6.00, 0.25 / 2.00)],
        );
        m.insert(
            "qwen/qwen3-30b-a3b-instruct-2507",
            vec![concentrate(
                "qwen3-30b-a3b-instruct-2507",
                0.15,
                0.60,
                0.1684,
            )],
        );
        m.insert(
            "qwen/qwen3-coder",
            vec![concentrate("qwen3-coder", 0.90, 2.70, 0.1684)],
        );

        m
    })
}

/// Insert Concentrate bindings ahead of any subscription-overflow-only tails.
pub fn with_concentrate_bindings(mut models: Vec<Model>) -> Vec<Model> {
    let table = concentrate_bindings_table();
    for model in &mut models {
        let Some(extra) = table.get(model.id.as_str()) else {
            continue;
        };
        if extra.is_empty() {
            continue;
        }
        // Index just after the last non-overflow binding (0 when every binding
        // is overflow-only). Prefer `rposition` over hand-rolled arithmetic so
        // cargo-mutants cannot flip `>`/`-=` into infinite loops.
        let at = model
            .providers
            .iter()
            .rposition(|b| !b.subscription_overflow_only)
            .map(|i| i + 1)
            .unwrap_or(0);
        model.providers.splice(at..at, extra.iter().cloned());
    }
    models
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{binding_for, resolve_binding, Catalog, StaticCatalog};
    use std::collections::HashSet;

    #[test]
    fn concentrate_routes_open_models_automatically() {
        let concentrate = HashSet::from([PROVIDER_CONCENTRATE.to_string()]);
        let cases = [
            (MODEL_MIMO_V26_PRO, "mimo-v2.6-pro"),
            ("qwen/qwen3.8-flash", "qwen3.8-flash"),
            ("inclusionai/ling-3.2-flash", "ling-3.2-flash"),
            (
                "deepseek/deepseek-v4.1-flash-1017",
                "deepseek-v4-1-flash-1017",
            ),
            ("moonshotai/kimi-k3.1", "kimi-k3-1-pro"),
        ];
        for (model_id, upstream) in cases {
            let model = StaticCatalog
                .by_id(model_id)
                .unwrap_or_else(|| panic!("missing catalog model {model_id}"));
            assert!(
                !model.capabilities.force_model_only,
                "{model_id} must be roster-eligible"
            );
            let binding = resolve_binding(model_id, &StaticCatalog, &concentrate)
                .unwrap_or_else(|| panic!("no concentrate binding for {model_id}"));
            assert_eq!(binding.provider, PROVIDER_CONCENTRATE);
            assert_eq!(binding.upstream_id.as_deref(), Some(upstream));
        }
    }

    #[test]
    fn concentrate_inserts_before_subscription_overflow_tail() {
        // Kills while-loop mutants that skip walking the overflow tail or walk
        // the wrong direction — Concentrate must land ahead of overflow-only.
        let models = vec![Model {
            id: "claude-haiku-4-5".into(),
            source: crate::catalog::Source::ClosedSource,
            tier: crate::catalog::Tier::Low,
            context_window: 200_000,
            max_output_tokens: None,
            capabilities: crate::catalog::Capabilities {
                supports_images: true,
                supports_tools: true,
                ..crate::catalog::Capabilities::default()
            },
            providers: vec![
                ProviderBinding::primary("anthropic", Pricing::new(1.0, 5.0).with_cache_read(0.10)),
                ProviderBinding {
                    subscription_overflow_only: true,
                    ..ProviderBinding::primary(
                        "openrouter",
                        Pricing::new(1.0, 5.0).with_cache_read(0.10),
                    )
                },
                ProviderBinding {
                    subscription_overflow_only: true,
                    ..ProviderBinding::primary(
                        "openai_gateway",
                        Pricing::new(1.0, 5.0).with_cache_read(0.10),
                    )
                },
            ],
        }];
        let out = with_concentrate_bindings(models);
        let providers: Vec<_> = out[0]
            .providers
            .iter()
            .map(|b| (b.provider.as_str(), b.subscription_overflow_only))
            .collect();
        assert_eq!(
            providers,
            vec![
                ("anthropic", false),
                (PROVIDER_CONCENTRATE, false),
                ("openrouter", true),
                ("openai_gateway", true),
            ]
        );
        // Concentrate must not become the last binding when an overflow tail exists.
        assert_ne!(providers.last().map(|p| p.0), Some(PROVIDER_CONCENTRATE));
    }

    #[test]
    fn concentrate_haiku_5_5_has_long_context_pricing() {
        let binding = binding_for("claude-haiku-5-5", PROVIDER_CONCENTRATE, &StaticCatalog)
            .expect("haiku-5-5 concentrate binding");
        assert!((binding.price.input_usd_per_1m - 0.10).abs() < 1e-9);
        assert!((binding.price.output_usd_per_1m - 0.50).abs() < 1e-9);
        let long = binding
            .price
            .long_context
            .as_ref()
            .expect("long context pricing");
        assert_eq!(long.threshold_tokens, 100_000);
        assert!((long.input_usd_per_1m - 0.50).abs() < 1e-9);
        assert!((long.output_usd_per_1m - 2.50).abs() < 1e-9);
    }

    #[test]
    fn open_models_appear_in_automatic_candidate_roster() {
        use crate::candidates::{filter_candidates, FilterRequest};
        let candidates = filter_candidates(&StaticCatalog, &FilterRequest::default());
        for id in [
            "qwen/qwen3.8-flash",
            "deepseek/deepseek-v4.1-flash-1017",
            "inclusionai/ling-3.2-flash",
            MODEL_MIMO_V26_PRO,
            "moonshotai/kimi-k3.1",
        ] {
            assert!(
                candidates.models.iter().any(|m| m == id),
                "{id} should be roster-eligible (not force_model_only)"
            );
        }
    }
}

//! Model catalog: metadata, provider bindings, costs, and capability flags.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::ids::ProviderId;
use crate::money::UsdMicros;

/// Closed vs open-source catalog provenance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    Unknown,
    ClosedSource,
    OpenSource,
}

/// Soft quality / cost tier used by escalation and HMM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    #[default]
    Unknown,
    Low,
    Mid,
    High,
}

/// Long-context price step (upstream `LongContextPricing`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LongContextPricing {
    pub threshold_tokens: u32,
    pub input_usd_per_1m: f64,
    pub output_usd_per_1m: f64,
    pub cache_write_multiplier: f64,
    pub cache_read_multiplier: f64,
}

/// Token pricing in USD per 1M tokens (converted to micros at the boundary).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct Pricing {
    pub input_usd_per_1m: f64,
    pub output_usd_per_1m: f64,
    pub cache_read_multiplier: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_context: Option<LongContextPricing>,
}

impl Pricing {
    pub const fn new(input_usd_per_1m: f64, output_usd_per_1m: f64) -> Self {
        Self {
            input_usd_per_1m,
            output_usd_per_1m,
            cache_read_multiplier: 0.0,
            long_context: None,
        }
    }

    pub const fn with_cache_read(mut self, multiplier: f64) -> Self {
        self.cache_read_multiplier = multiplier;
        self
    }

    pub fn with_long_context(mut self, long: LongContextPricing) -> Self {
        self.long_context = Some(long);
        self
    }

    /// Estimate input cost in USD micros for `tokens` fresh input tokens.
    pub fn input_cost_micros(&self, tokens: i64) -> i64 {
        self.input_cost(tokens).as_i64()
    }

    /// Estimate output cost in USD micros for `tokens` output tokens.
    pub fn output_cost_micros(&self, tokens: i64) -> i64 {
        self.output_cost(tokens).as_i64()
    }

    /// Typed input cost in [`UsdMicros`].
    pub fn input_cost(&self, tokens: i64) -> UsdMicros {
        UsdMicros::from_raw(usd_to_micros(
            tokens as f64 / 1_000_000.0 * self.input_usd_per_1m,
        ))
    }

    /// Typed output cost in [`UsdMicros`].
    pub fn output_cost(&self, tokens: i64) -> UsdMicros {
        UsdMicros::from_raw(usd_to_micros(
            tokens as f64 / 1_000_000.0 * self.output_usd_per_1m,
        ))
    }
}

/// Convert a USD amount to integer micros (1 USD = 1_000_000 micros).
///
/// Non-finite and negative inputs clamp to `0`. Out-of-range finite values
/// saturate at `i64` bounds via the float→int cast rules (still non-negative
/// for non-negative inputs).
///
/// Note for Kani: full IEEE-754 coverage of `f64` multiply/round is limited;
/// harnesses assume finite inputs or assert only sign/NaN clamps.
#[cfg_attr(kani, kani::requires(true))]
#[cfg_attr(kani, kani::ensures(|result| *result >= 0))]
pub fn usd_to_micros(usd: f64) -> i64 {
    let result = if !usd.is_finite() || usd < 0.0 {
        0
    } else {
        (usd * 1_000_000.0).round() as i64
    };
    crate::contract::ensures(
        crate::contract::pricing::usd_to_micros_post(result),
        "usd_to_micros >= 0",
    );
    result
}

/// Saturating sum of two USD-micros quantities used by cost gates / telemetry.
///
/// Both sides are expected to be non-negative; the result never wraps to a
/// negative value (debug overflow panics are also avoided).
#[cfg_attr(kani, kani::requires(a >= 0 && b >= 0))]
#[cfg_attr(kani, kani::ensures(|result| *result >= 0))]
pub fn add_cost_micros(a: i64, b: i64) -> i64 {
    crate::contract::requires(
        crate::contract::pricing::add_cost_micros_pre(a, b),
        "add_cost_micros nonneg inputs",
    );
    let result = a.saturating_add(b);
    crate::contract::ensures(
        crate::contract::pricing::add_cost_micros_post(result),
        "add_cost_micros >= 0",
    );
    result
}

/// One upstream binding for a catalog model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderBinding {
    pub provider: ProviderId,
    pub upstream_id: Option<String>,
    pub price: Pricing,
    pub context_window: Option<u32>,
    pub max_images_per_request: Option<u32>,
    pub force_model_only: bool,
    pub subscription_overflow_only: bool,
}

impl ProviderBinding {
    pub fn primary(provider: impl Into<ProviderId>, price: Pricing) -> Self {
        Self {
            provider: provider.into(),
            upstream_id: None,
            price,
            context_window: None,
            max_images_per_request: None,
            force_model_only: false,
            subscription_overflow_only: false,
        }
    }

    pub fn with_upstream(mut self, upstream_id: impl Into<String>) -> Self {
        self.upstream_id = Some(upstream_id.into());
        self
    }

    pub fn with_max_images(mut self, max_images: u32) -> Self {
        self.max_images_per_request = Some(max_images);
        self
    }
}

/// Routable (non-force-only, non-overflow) bindings in catalog order.
pub fn routable_bindings(model: &Model) -> impl Iterator<Item = &ProviderBinding> {
    model
        .providers
        .iter()
        .filter(|b| !b.subscription_overflow_only && !b.force_model_only)
}

/// First routable binding whose provider is in `available`.
pub fn resolve_binding<'a>(
    model_id: &str,
    catalog: &'a dyn Catalog,
    available: &std::collections::HashSet<String>,
) -> Option<&'a ProviderBinding> {
    let model = catalog.by_id(model_id)?;
    routable_bindings(model).find(|b| available.contains(b.provider.as_str()))
}

/// Binding for an exact `(model, provider)` pair (includes force-only).
pub fn binding_for<'a>(
    model_id: &str,
    provider: &str,
    catalog: &'a dyn Catalog,
) -> Option<&'a ProviderBinding> {
    let model = catalog.by_id(model_id)?;
    model.providers.iter().find(|b| b.provider == provider)
}

/// Capability flags used by candidate filtering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Capabilities {
    pub supports_images: bool,
    pub supports_tools: bool,
    pub requires_signed_tool_history: bool,
    pub force_model_only: bool,
}

/// One catalog model entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    pub source: Source,
    pub tier: Tier,
    pub context_window: u32,
    pub max_output_tokens: Option<u32>,
    pub capabilities: Capabilities,
    pub providers: Vec<ProviderBinding>,
}

impl Model {
    /// Bindings usable for automatic routing (skips force-only / overflow-only).
    pub fn routable_bindings(&self) -> impl Iterator<Item = &ProviderBinding> {
        self.providers
            .iter()
            .filter(|b| !b.subscription_overflow_only && !b.force_model_only)
    }

    /// First non-overflow, non-force-only binding (catalog order).
    pub fn primary_binding(&self) -> Option<&ProviderBinding> {
        self.routable_bindings().next()
    }

    /// Binding preferring `preferred_provider` when present and routable.
    pub fn binding_preferring(&self, preferred_provider: Option<&str>) -> Option<&ProviderBinding> {
        let routable: Vec<_> = self
            .providers
            .iter()
            .filter(|b| !b.subscription_overflow_only && !b.force_model_only)
            .collect();
        if routable.is_empty() {
            return None;
        }
        if let Some(preferred) = preferred_provider.filter(|p| !p.is_empty()) {
            if let Some(hit) = routable.iter().find(|b| b.provider == preferred) {
                return Some(*hit);
            }
        }
        routable.into_iter().next()
    }

    pub fn context_window_for(&self, provider: Option<&str>) -> u32 {
        if let Some(provider) = provider {
            if let Some(binding) = self.providers.iter().find(|b| b.provider == provider) {
                if let Some(window) = binding.context_window {
                    return window;
                }
            }
        }
        self.context_window
    }
}

/// Read-only catalog port (static table today; DB/remote later).
pub trait Catalog: Send + Sync {
    fn models(&self) -> &[Model];

    fn by_id(&self, id: &str) -> Option<&Model> {
        self.models().iter().find(|m| m.id == id)
    }

    fn model_ids(&self) -> Vec<String> {
        self.models().iter().map(|m| m.id.clone()).collect()
    }
}

/// Whether `id` is permitted by `boundary` (unrestricted always passes).
pub fn permitted_by(
    catalog: &dyn Catalog,
    boundary: &crate::eligibility::Boundary,
    id: &str,
) -> bool {
    if !boundary.restricts() {
        return true;
    }
    match catalog.by_id(id) {
        Some(model) => boundary.permits_source(model.source),
        None => false,
    }
}

/// Upstream `catalog.CheckEligibility` — error when the boundary refuses `id`.
pub fn check_eligibility(
    catalog: &dyn Catalog,
    boundary: &crate::eligibility::Boundary,
    id: &str,
) -> Result<(), crate::eligibility::ModelIneligible> {
    if permitted_by(catalog, boundary, id) {
        Ok(())
    } else {
        Err(crate::eligibility::ModelIneligible)
    }
}

/// In-process Anthropic + OpenAI self-hosted subset.
#[derive(Debug, Default, Clone, Copy)]
pub struct StaticCatalog;

impl Catalog for StaticCatalog {
    fn models(&self) -> &[Model] {
        self_hosted_models()
    }

    fn by_id(&self, id: &str) -> Option<&Model> {
        self_hosted_index().get(id).copied()
    }
}

fn self_hosted_index() -> &'static HashMap<&'static str, &'static Model> {
    static INDEX: OnceLock<HashMap<&'static str, &'static Model>> = OnceLock::new();
    INDEX.get_or_init(|| {
        self_hosted_models()
            .iter()
            .map(|m| (m.id.as_str(), m))
            .collect()
    })
}

fn self_hosted_models() -> &'static [Model] {
    static MODELS: OnceLock<Vec<Model>> = OnceLock::new();
    MODELS.get_or_init(build_self_hosted_models).as_slice()
}

/// Append `right` onto `left` (Go `append(left, right...)`).
///
/// Catalog assembly must nest these calls over **named** family slices — not
/// `slices.Concat` / multi-`extend` — so downstream catalog AST parsers that
/// only follow nested `append` of named model slices keep working (upstream
/// `29fd54c` / #3283).
fn append_models(mut left: Vec<Model>, right: Vec<Model>) -> Vec<Model> {
    left.extend(right);
    left
}

fn build_self_hosted_models() -> Vec<Model> {
    // Bind named family slices first, then nest-append them (Solum subset of
    // upstream `qwenModels` + open-roster stand-in for the remaining named
    // blocks). Do not flatten via concat / sequential multi-extend.
    let qwen_models = crate::catalog_qwen::qwen_models();
    let open_roster_models = crate::catalog_open_roster::open_roster_models();
    let models = append_models(
        anthropic_openai_models(),
        append_models(qwen_models, open_roster_models),
    );
    crate::concentrate_bindings::with_concentrate_bindings(models)
}

fn anthropic_openai_models() -> Vec<Model> {
    let anthropic = |input: f64, output: f64, cache: f64| {
        ProviderBinding::primary(
            "anthropic",
            Pricing::new(input, output).with_cache_read(cache),
        )
    };
    let openai = |input: f64, output: f64, cache: f64| {
        ProviderBinding::primary("openai", Pricing::new(input, output).with_cache_read(cache))
    };

    let caps = |images: bool| Capabilities {
        supports_images: images,
        supports_tools: true,
        requires_signed_tool_history: false,
        force_model_only: false,
    };

    vec![
        Model {
            id: "claude-haiku-4-5".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 200_000,
            max_output_tokens: None,
            capabilities: caps(true),
            providers: vec![anthropic(1.0, 5.0, 0.10)],
        },
        Model {
            id: "claude-haiku-5-5".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 1_000_000,
            max_output_tokens: None,
            capabilities: caps(true),
            providers: vec![ProviderBinding::primary(
                "anthropic",
                Pricing::new(0.10, 0.50)
                    .with_cache_read(0.10)
                    .with_long_context(LongContextPricing {
                        threshold_tokens: 100_000,
                        input_usd_per_1m: 0.50,
                        output_usd_per_1m: 2.50,
                        cache_write_multiplier: 1.25,
                        cache_read_multiplier: 0.10,
                    }),
            )],
        },
        Model {
            id: "claude-sonnet-4-5".into(),
            source: Source::ClosedSource,
            tier: Tier::Mid,
            context_window: 200_000,
            max_output_tokens: None,
            capabilities: caps(true),
            providers: vec![anthropic(3.0, 15.0, 0.10)],
        },
        Model {
            id: "claude-sonnet-4-6".into(),
            source: Source::ClosedSource,
            tier: Tier::Mid,
            context_window: 200_000,
            max_output_tokens: None,
            capabilities: caps(true),
            providers: vec![anthropic(3.0, 15.0, 0.10)],
        },
        Model {
            id: "claude-opus-4-5".into(),
            source: Source::ClosedSource,
            tier: Tier::High,
            context_window: 200_000,
            max_output_tokens: None,
            capabilities: caps(true),
            providers: vec![anthropic(5.0, 25.0, 0.10)],
        },
        Model {
            id: "claude-opus-4-6".into(),
            source: Source::ClosedSource,
            tier: Tier::High,
            context_window: 200_000,
            max_output_tokens: None,
            capabilities: caps(true),
            providers: vec![anthropic(5.0, 25.0, 0.10)],
        },
        Model {
            id: "gpt-4.1-nano".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 1_047_576,
            max_output_tokens: None,
            capabilities: caps(true),
            providers: vec![openai(0.10, 0.40, 0.25)],
        },
        Model {
            id: "gpt-4.1-mini".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 1_047_576,
            max_output_tokens: None,
            capabilities: caps(true),
            providers: vec![openai(0.40, 1.60, 0.25)],
        },
        Model {
            id: "gpt-4.1".into(),
            source: Source::ClosedSource,
            tier: Tier::Mid,
            context_window: 1_047_576,
            max_output_tokens: None,
            capabilities: caps(true),
            providers: vec![openai(2.00, 8.00, 0.25)],
        },
        Model {
            id: "gpt-4o-mini".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 128_000,
            max_output_tokens: None,
            capabilities: caps(true),
            providers: vec![openai(0.15, 0.60, 0.50)],
        },
        Model {
            id: "gpt-4o".into(),
            source: Source::ClosedSource,
            tier: Tier::Mid,
            context_window: 128_000,
            max_output_tokens: None,
            capabilities: caps(true),
            providers: vec![openai(2.50, 10.00, 0.50)],
        },
        Model {
            id: "gpt-5-nano".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 400_000,
            max_output_tokens: None,
            capabilities: caps(true),
            providers: vec![openai(0.10, 0.40, 0.10)],
        },
        Model {
            id: "gpt-5-mini".into(),
            source: Source::ClosedSource,
            tier: Tier::Mid,
            context_window: 400_000,
            max_output_tokens: None,
            capabilities: caps(true),
            providers: vec![openai(0.50, 2.00, 0.10)],
        },
        Model {
            id: "gpt-5".into(),
            source: Source::ClosedSource,
            tier: Tier::High,
            context_window: 400_000,
            max_output_tokens: None,
            capabilities: caps(true),
            providers: vec![openai(2.50, 10.00, 0.10)],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_hosted_subset_keeps_anthropic_openai_core_plus_open_roster() {
        let catalog = StaticCatalog;
        assert!(!catalog.models().is_empty());
        let allowed = [
            "anthropic",
            "openai",
            "concentrate",
            "deepinfra",
            "fireworks",
            "openrouter",
            "together",
        ];
        for model in catalog.models() {
            let providers: Vec<_> = model
                .providers
                .iter()
                .map(|b| b.provider.as_str())
                .collect();
            assert!(
                providers.iter().all(|p| allowed.contains(p)),
                "unexpected providers for {}: {providers:?}",
                model.id
            );
        }
        assert!(catalog.by_id("claude-sonnet-4-5").is_some());
        assert!(catalog.by_id("gpt-4.1-mini").is_some());
        assert!(catalog.by_id("claude-haiku-5-5").is_some());
        assert!(catalog.by_id("qwen/qwen3.8-flash").is_some());
        assert!(catalog.by_id("gemini-2.5-pro").is_none());
        // Concentrate binding is layered onto Anthropic/OpenAI arms.
        let haiku = catalog.by_id("claude-haiku-4-5").expect("haiku");
        assert!(haiku.providers.iter().any(|b| b.provider == "concentrate"));
    }

    #[test]
    fn nested_append_preserves_named_family_block_order() {
        // Upstream 29fd54c: nested append keeps family blocks contiguous in
        // core → qwen → open-roster order (Solum stand-in for the remaining
        // named slices).
        let ids: Vec<&str> = StaticCatalog
            .models()
            .iter()
            .map(|m| m.id.as_str())
            .collect();
        let core_last = ids
            .iter()
            .rposition(|id| *id == "gpt-5" || *id == "claude-haiku-5-5")
            .expect("core family present");
        let qwen_first = ids
            .iter()
            .position(|id| id.starts_with("qwen/"))
            .expect("qwen family present");
        let open_first = ids
            .iter()
            .position(|id| {
                *id == "deepseek/deepseek-v4.1-flash-1017"
                    || *id == "inclusionai/ling-3.2-flash"
                    || *id == "moonshotai/kimi-k3.1"
            })
            .expect("open-roster family present");
        assert!(
            core_last < qwen_first,
            "qwen block must follow anthropic/openai core (core_last={core_last}, qwen_first={qwen_first})"
        );
        assert!(
            qwen_first < open_first,
            "open-roster block must follow qwen (qwen_first={qwen_first}, open_first={open_first})"
        );
        // Contiguous qwen block: no open-roster id between first and last qwen.
        let qwen_last = ids
            .iter()
            .rposition(|id| id.starts_with("qwen/"))
            .expect("qwen family present");
        assert!(
            ids[qwen_first..=qwen_last]
                .iter()
                .all(|id| id.starts_with("qwen/")),
            "qwen family must stay contiguous under nested append"
        );
    }

    #[test]
    fn append_models_extends_without_aliasing_right_slice_contents() {
        let left = vec![Model {
            id: "a".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 1,
            max_output_tokens: None,
            capabilities: Capabilities::default(),
            providers: vec![],
        }];
        let right = vec![Model {
            id: "b".into(),
            source: Source::OpenSource,
            tier: Tier::Mid,
            context_window: 2,
            max_output_tokens: None,
            capabilities: Capabilities::default(),
            providers: vec![],
        }];
        let out = append_models(left, right);
        assert_eq!(
            out.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["a", "b"]
        );
    }

    #[test]
    fn pricing_micros_round_trip() {
        let price = Pricing::new(1.0, 5.0);
        assert_eq!(price.input_cost_micros(1_000_000), 1_000_000);
        assert_eq!(price.output_cost_micros(1_000_000), 5_000_000);
        assert_eq!(usd_to_micros(f64::NAN), 0);
    }

    #[test]
    fn input_cost_micros_scales_with_price_not_division() {
        // price ≠ 1.0 so tokens/1e6 * price differs from tokens/1e6 / price
        let price = Pricing::new(3.0, 15.0);
        assert_eq!(price.input_cost_micros(1_000_000), 3_000_000);
        assert_eq!(price.input_cost_micros(500_000), 1_500_000);
    }

    #[test]
    fn usd_to_micros_clamps_negative_and_non_finite() {
        assert_eq!(usd_to_micros(-1.0), 0);
        assert_eq!(usd_to_micros(f64::NEG_INFINITY), 0);
        assert_eq!(usd_to_micros(f64::INFINITY), 0);
        assert_eq!(usd_to_micros(0.0), 0);
        assert_eq!(usd_to_micros(1.5), 1_500_000);
    }

    #[test]
    fn add_cost_micros_saturates_instead_of_wrapping() {
        assert_eq!(add_cost_micros(i64::MAX, 1), i64::MAX);
        assert_eq!(add_cost_micros(1_000, 2_000), 3_000);
    }

    #[test]
    fn routable_bindings_requires_neither_force_nor_overflow() {
        // Kills `&&` → `||` in routable_bindings: either flag alone must exclude.
        let model = Model {
            id: "mixed".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 8_000,
            max_output_tokens: None,
            capabilities: Capabilities::default(),
            providers: vec![
                binding("anthropic", false, false),
                binding("openai", true, false),
                binding("openrouter", false, true),
                binding("fireworks", true, true),
            ],
        };
        let routable: Vec<_> = routable_bindings(&model)
            .map(|b| b.provider.as_str())
            .collect();
        assert_eq!(routable, vec!["anthropic"]);
        assert!(!routable.iter().any(|p| *p == "openai"));
        assert!(!routable.iter().any(|p| *p == "openrouter"));
    }

    #[test]
    fn binding_for_matches_exact_provider_only() {
        let model = Model {
            id: "exact".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 8_000,
            max_output_tokens: None,
            capabilities: Capabilities::default(),
            providers: vec![
                binding("anthropic", false, false),
                binding("openai", false, false),
            ],
        };
        // Local catalog so we exercise binding_for, not StaticCatalog.
        struct One(Model);
        impl Catalog for One {
            fn models(&self) -> &[Model] {
                std::slice::from_ref(&self.0)
            }
        }
        let catalog = One(model);
        let hit = binding_for("exact", "openai", &catalog).expect("openai binding");
        assert_eq!(hit.provider, "openai");
        assert!(binding_for("exact", "concentrate", &catalog).is_none());
        // Wrong-provider mutant (`==` → `!=`) would return anthropic here.
        assert_ne!(
            binding_for("exact", "openai", &catalog)
                .unwrap()
                .provider
                .as_str(),
            "anthropic"
        );
    }

    #[test]
    fn preferred_provider_binding() {
        let model = Model {
            id: "multi".into(),
            source: Source::ClosedSource,
            tier: Tier::Mid,
            context_window: 100_000,
            max_output_tokens: None,
            capabilities: Capabilities::default(),
            providers: vec![
                ProviderBinding::primary("anthropic", Pricing::new(1.0, 1.0)),
                ProviderBinding::primary("openai", Pricing::new(2.0, 2.0)),
            ],
        };
        assert_eq!(
            model.binding_preferring(Some("openai")).unwrap().provider,
            "openai"
        );
        assert_eq!(
            model.binding_preferring(None).unwrap().provider,
            "anthropic"
        );
    }

    fn binding(provider: &str, force: bool, overflow: bool) -> ProviderBinding {
        ProviderBinding {
            force_model_only: force,
            subscription_overflow_only: overflow,
            ..ProviderBinding::primary(provider, Pricing::new(1.0, 1.0))
        }
    }

    #[test]
    fn primary_binding_skips_force_and_overflow_only() {
        let model = Model {
            id: "skip".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 8_000,
            max_output_tokens: None,
            capabilities: Capabilities::default(),
            providers: vec![
                binding("anthropic", true, false),
                binding("openai", false, true),
                binding("anthropic", false, false),
            ],
        };
        let primary = model.primary_binding().expect("routable binding");
        assert_eq!(primary.provider, "anthropic");
        assert!(!primary.force_model_only);
        assert!(!primary.subscription_overflow_only);

        let only_non_routable = Model {
            id: "blocked".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 8_000,
            max_output_tokens: None,
            capabilities: Capabilities::default(),
            providers: vec![
                binding("anthropic", true, false),
                binding("openai", false, true),
            ],
        };
        assert!(only_non_routable.primary_binding().is_none());
    }

    #[test]
    fn binding_preferring_ignores_non_routable_preferred() {
        let model = Model {
            id: "pref".into(),
            source: Source::ClosedSource,
            tier: Tier::Mid,
            context_window: 100_000,
            max_output_tokens: None,
            capabilities: Capabilities::default(),
            providers: vec![
                binding("anthropic", false, false),
                binding("openai", true, false),
                binding("openai", false, true),
            ],
        };
        // Preferred openai has only force/overflow bindings → fall back to anthropic.
        assert_eq!(
            model.binding_preferring(Some("openai")).unwrap().provider,
            "anthropic"
        );
        assert_eq!(
            model
                .binding_preferring(Some("anthropic"))
                .unwrap()
                .provider,
            "anthropic"
        );
    }

    #[test]
    fn context_window_for_uses_provider_override() {
        let model = Model {
            id: "windows".into(),
            source: Source::ClosedSource,
            tier: Tier::Mid,
            context_window: 100_000,
            max_output_tokens: None,
            capabilities: Capabilities::default(),
            providers: vec![ProviderBinding {
                context_window: Some(200_000),
                ..ProviderBinding::primary("anthropic", Pricing::new(1.0, 1.0))
            }],
        };
        assert_eq!(model.context_window_for(Some("anthropic")), 200_000);
        assert_eq!(model.context_window_for(Some("openai")), 100_000);
        assert_eq!(model.context_window_for(None), 100_000);
    }

    /// Uses trait-default `by_id` / `model_ids` (StaticCatalog overrides `by_id`).
    struct DefaultMethodCatalog;

    impl Catalog for DefaultMethodCatalog {
        fn models(&self) -> &[Model] {
            StaticCatalog.models()
        }
    }

    #[test]
    fn catalog_default_by_id_finds_and_misses() {
        let catalog = DefaultMethodCatalog;
        let hit = catalog.by_id("gpt-4.1-mini").expect("known model");
        assert_eq!(hit.id, "gpt-4.1-mini");
        assert!(catalog.by_id("not-a-real-model").is_none());
    }

    #[test]
    fn catalog_default_model_ids_lists_catalog_order() {
        let catalog = DefaultMethodCatalog;
        let ids = catalog.model_ids();
        let expected: Vec<String> = catalog.models().iter().map(|m| m.id.clone()).collect();
        assert_eq!(ids, expected);
        assert!(!ids.is_empty());
        assert!(ids.iter().any(|id| id == "claude-haiku-4-5"));
        assert!(ids.iter().any(|id| id == "gpt-5"));
    }

    #[test]
    fn permitted_by_and_check_eligibility_respect_boundary() {
        use crate::eligibility::Boundary;

        let catalog = StaticCatalog;
        let open = Boundary::max_open_source_only();
        // Static catalog models are closed-source.
        assert!(!permitted_by(&catalog, &open, "claude-haiku-4-5"));
        assert!(check_eligibility(&catalog, &open, "claude-haiku-4-5").is_err());
        assert!(!permitted_by(&catalog, &open, "missing-model"));
        assert!(check_eligibility(&catalog, &open, "missing-model").is_err());

        let free = Boundary::unrestricted();
        assert!(permitted_by(&catalog, &free, "claude-haiku-4-5"));
        assert!(check_eligibility(&catalog, &free, "claude-haiku-4-5").is_ok());
        // Unrestricted still permits unknown ids (upstream CheckEligibility only
        // fails when the boundary restricts).
        assert!(permitted_by(&catalog, &free, "missing-model"));
        assert!(check_eligibility(&catalog, &free, "missing-model").is_ok());
    }

    #[test]
    fn routable_bindings_skips_force_and_overflow() {
        let model = Model {
            id: "skip".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 8_000,
            max_output_tokens: None,
            capabilities: Capabilities::default(),
            providers: vec![
                binding("anthropic", true, false),
                binding("openai", false, true),
                binding("anthropic", false, false),
            ],
        };
        let routable: Vec<_> = model.routable_bindings().collect();
        assert_eq!(routable.len(), 1);
        assert_eq!(routable[0].provider, "anthropic");
        assert!(!routable[0].force_model_only);
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    fn usd_to_micros_never_negative() {
        let usd: f64 = kani::any();
        // f64 multiply/round is only partially modeled; the clamp still holds
        // for every bit-pattern Kani explores.
        let micros = usd_to_micros(usd);
        assert!(micros >= 0);
    }

    #[kani::proof_for_contract(usd_to_micros)]
    fn check_usd_to_micros_contract() {
        let usd: f64 = kani::any();
        let _ = usd_to_micros(usd);
    }

    #[kani::proof]
    fn add_cost_micros_nonneg_when_inputs_nonneg() {
        let a: i64 = kani::any();
        let b: i64 = kani::any();
        kani::assume(a >= 0);
        kani::assume(b >= 0);
        let sum = add_cost_micros(a, b);
        assert!(sum >= 0);
        assert!(sum >= a);
        assert!(sum >= b);
    }

    #[kani::proof_for_contract(add_cost_micros)]
    fn check_add_cost_micros_contract() {
        let a: i64 = kani::any();
        let b: i64 = kani::any();
        let _ = add_cost_micros(a, b);
    }
}

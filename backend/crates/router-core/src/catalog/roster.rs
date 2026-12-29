//! Static self-hosted model roster data.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::binding::ProviderBinding;
use super::model::{Capabilities, Model, Source, Tier};
use super::pricing::{LongContextPricing, Pricing};

pub(super) fn self_hosted_index() -> &'static HashMap<&'static str, &'static Model> {
    static INDEX: OnceLock<HashMap<&'static str, &'static Model>> = OnceLock::new();
    INDEX.get_or_init(|| {
        self_hosted_models()
            .iter()
            .map(|m| (m.id.as_str(), m))
            .collect()
    })
}

pub(super) fn self_hosted_models() -> &'static [Model] {
    static MODELS: OnceLock<Vec<Model>> = OnceLock::new();
    MODELS.get_or_init(build_self_hosted_models).as_slice()
}

/// Append `right` onto `left` (Go `append(left, right...)`).
///
/// Catalog assembly must nest these calls over **named** family slices — not
/// `slices.Concat` / multi-`extend` — so downstream catalog AST parsers that
/// only follow nested `append` of named model slices keep working (upstream
/// `29fd54c` / #3283).
pub(super) fn append_models(mut left: Vec<Model>, right: Vec<Model>) -> Vec<Model> {
    left.extend(right);
    left
}

pub(super) fn build_self_hosted_models() -> Vec<Model> {
    // Bind named family slices first, then nest-append them (Solum subset of
    // upstream `qwenModels` + open-roster stand-in for the remaining named
    // blocks). Do not flatten via concat / sequential multi-extend.
    let qwen_models = crate::catalog_qwen::qwen_models();
    let open_roster_models = crate::catalog_open_roster::open_roster_models();
    let force_only_models = crate::catalog_force_only::force_only_models();
    let models = append_models(
        anthropic_openai_models(),
        append_models(
            qwen_models,
            append_models(open_roster_models, force_only_models),
        ),
    );
    crate::concentrate_bindings::with_concentrate_bindings(models)
}

pub(super) fn anthropic_openai_models() -> Vec<Model> {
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

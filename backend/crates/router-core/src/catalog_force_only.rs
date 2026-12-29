//! Force-model-only catalog entries (openrouter passthrough; upstream #3319).

use crate::catalog::{Capabilities, Model, Pricing, ProviderBinding, Source, Tier};

/// Models that require an explicit `model` id (not HMM roster candidates).
pub fn force_only_models() -> Vec<Model> {
    let caps = |images: bool| Capabilities {
        supports_images: images,
        supports_tools: true,
        requires_signed_tool_history: false,
        force_model_only: true,
    };

    vec![
        Model {
            id: "meta/muse-ember-1.1".into(),
            source: Source::OpenSource,
            tier: Tier::Low,
            context_window: 1_048_576,
            max_output_tokens: Some(524_288),
            capabilities: caps(false),
            providers: vec![ProviderBinding::primary(
                "openrouter",
                Pricing::new(0.07, 0.35).with_cache_read(0.002 / 0.07),
            )],
        },
        Model {
            id: "inclusionai/ling-3.2-air".into(),
            source: Source::OpenSource,
            tier: Tier::Low,
            context_window: 262_144,
            max_output_tokens: Some(32_768),
            capabilities: caps(true),
            providers: vec![ProviderBinding::primary(
                "openrouter",
                Pricing::new(0.50, 1.00).with_cache_read(0.05 / 0.50),
            )],
        },
        Model {
            id: "z-ai/glm-5.4".into(),
            source: Source::OpenSource,
            tier: Tier::High,
            context_window: 1_048_576,
            max_output_tokens: Some(131_072),
            capabilities: caps(true),
            providers: vec![ProviderBinding::primary(
                "openrouter",
                Pricing::new(1.40, 4.40).with_cache_read(0.26 / 1.40),
            )],
        },
        Model {
            id: "qwen/qwen3.8-flash-next".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 262_144,
            max_output_tokens: Some(32_768),
            capabilities: caps(false),
            providers: vec![ProviderBinding::primary(
                "openrouter",
                Pricing::new(0.15, 0.50).with_cache_read(0.03 / 0.15),
            )],
        },
    ]
}

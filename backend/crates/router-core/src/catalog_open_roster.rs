//! Open models promoted to automatic roster eligibility (upstream eb256eef).

use crate::catalog::{Capabilities, Model, Pricing, ProviderBinding, Source, Tier};
use crate::concentrate_bindings::MODEL_MIMO_V26_PRO;

/// Open-weight / Concentrate-served models that are roster-eligible.
pub fn open_roster_models() -> Vec<Model> {
    let caps = |images: bool| Capabilities {
        supports_images: images,
        supports_tools: true,
        requires_signed_tool_history: false,
        force_model_only: false,
    };

    vec![
        // Promoted from force-only → automatic roster.
        Model {
            id: "deepseek/deepseek-v4.1-flash-1017".into(),
            source: Source::OpenSource,
            tier: Tier::Low,
            context_window: 1_048_576,
            max_output_tokens: Some(131_072),
            capabilities: caps(true),
            providers: vec![
                ProviderBinding::primary(
                    "fireworks",
                    Pricing::new(0.300, 1.200).with_cache_read(0.006 / 0.300),
                )
                .with_upstream("accounts/fireworks/models/deepseek-v4p1-flash-1017"),
                ProviderBinding::primary(
                    "deepinfra",
                    Pricing::new(0.200, 0.600).with_cache_read(0.03),
                )
                .with_upstream("deepseek-ai/DeepSeek-V4.1-Flash-1017"),
            ],
        },
        Model {
            id: "deepseek/deepseek-v4.1-flash-1214".into(),
            source: Source::OpenSource,
            tier: Tier::Low,
            context_window: 1_048_576,
            max_output_tokens: Some(131_072),
            capabilities: caps(true),
            providers: vec![ProviderBinding::primary(
                "fireworks",
                Pricing::new(0.150, 0.600).with_cache_read(0.003 / 0.150),
            )
            .with_upstream("accounts/fireworks/models/deepseek-v4p1-flash-1214")],
        },
        Model {
            id: "inclusionai/ling-3.2-flash".into(),
            source: Source::OpenSource,
            tier: Tier::Low,
            context_window: 262_144,
            max_output_tokens: Some(32_768),
            capabilities: caps(true),
            providers: vec![
                ProviderBinding::primary(
                    "deepinfra",
                    Pricing::new(0.300, 0.900).with_cache_read(0.20),
                )
                .with_upstream("inclusionAI/Ling-3.2-flash"),
                ProviderBinding::primary(
                    "openrouter",
                    Pricing::new(0.300, 0.900).with_cache_read(0.20),
                ),
            ],
        },
        Model {
            id: MODEL_MIMO_V26_PRO.into(),
            source: Source::OpenSource,
            tier: Tier::High,
            context_window: 1_048_576,
            max_output_tokens: Some(131_072),
            capabilities: caps(true),
            providers: vec![
                ProviderBinding::primary(
                    "deepinfra",
                    Pricing::new(0.435, 0.870).with_cache_read(0.0036 / 0.435),
                )
                .with_upstream("XiaomiMiMo/MiMo-V2.6-Pro")
                .with_max_images(4),
                ProviderBinding::primary(
                    "openrouter",
                    Pricing::new(0.435, 0.870).with_cache_read(0.10),
                ),
            ],
        },
        Model {
            id: "stepfun/step-5".into(),
            source: Source::OpenSource,
            tier: Tier::Mid,
            context_window: 1_000_000,
            max_output_tokens: Some(64_000),
            capabilities: caps(false),
            providers: vec![ProviderBinding::primary(
                "together",
                Pricing::new(1.000, 2.700).with_cache_read(0.10),
            )],
        },
        Model {
            id: "moonshotai/kimi-k3.1".into(),
            source: Source::OpenSource,
            tier: Tier::High,
            context_window: 1_048_576,
            max_output_tokens: None,
            capabilities: caps(true),
            providers: vec![
                ProviderBinding::primary(
                    "fireworks",
                    Pricing::new(2.000, 10.000).with_cache_read(0.10),
                )
                .with_upstream("accounts/fireworks/models/kimi-k3p1-pro"),
                ProviderBinding::primary(
                    "together",
                    Pricing::new(2.000, 10.000).with_cache_read(0.10),
                )
                .with_upstream("moonshotai/Kimi-K3.1-Pro"),
                ProviderBinding::primary(
                    "openrouter",
                    Pricing::new(2.000, 10.000).with_cache_read(0.10),
                )
                .with_upstream("moonshotai/kimi-k3.1-pro"),
            ],
        },
    ]
}

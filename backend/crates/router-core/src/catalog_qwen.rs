//! Qwen family catalog entries (upstream `catalog_qwen.go`).
//!
//! `qwen/qwen3.8-flash` is roster-eligible (not force-model-only) after
//! upstream `eb256eef` / #3276.

use crate::catalog::{Capabilities, Model, Pricing, ProviderBinding, Source, Tier};

/// Qwen models assembled separately so catalog parsers can nest-append them.
pub fn qwen_models() -> Vec<Model> {
    let caps = |images: bool| Capabilities {
        supports_images: images,
        supports_tools: true,
        requires_signed_tool_history: false,
        force_model_only: false,
    };

    vec![
        Model {
            id: "qwen/qwen3-30b-a3b-instruct-2507".into(),
            source: Source::OpenSource,
            tier: Tier::Mid,
            context_window: 262_144,
            max_output_tokens: None,
            capabilities: caps(false),
            providers: vec![
                ProviderBinding::primary(
                    "fireworks",
                    Pricing::new(0.150, 0.600).with_cache_read(0.1684),
                )
                .with_upstream("accounts/fireworks/models/qwen3-30b-a3b-instruct-2507"),
                ProviderBinding::primary(
                    "openrouter",
                    Pricing::new(0.100, 0.300).with_cache_read(0.10),
                ),
            ],
        },
        Model {
            id: "qwen/qwen3-coder".into(),
            source: Source::OpenSource,
            tier: Tier::High,
            context_window: 262_144,
            max_output_tokens: None,
            capabilities: caps(false),
            providers: vec![
                ProviderBinding::primary(
                    "fireworks",
                    Pricing::new(0.900, 2.700).with_cache_read(0.1684),
                )
                .with_upstream("accounts/fireworks/models/qwen3-coder-480b-a35b-instruct"),
                ProviderBinding::primary(
                    "openrouter",
                    Pricing::new(1.000, 5.000).with_cache_read(0.10),
                ),
            ],
        },
        Model {
            id: "qwen/qwen3.5-flash-02-23".into(),
            source: Source::OpenSource,
            tier: Tier::Low,
            context_window: 1_000_000,
            max_output_tokens: Some(65_536),
            capabilities: caps(false),
            providers: vec![ProviderBinding::primary(
                "openrouter",
                Pricing::new(0.050, 0.150).with_cache_read(0.10),
            )],
        },
        Model {
            id: "qwen/qwen3.7-plus".into(),
            source: Source::OpenSource,
            tier: Tier::Unknown,
            context_window: 262_144,
            max_output_tokens: None,
            capabilities: caps(true),
            providers: vec![ProviderBinding::primary(
                "fireworks",
                Pricing::new(0.400, 1.600).with_cache_read(0.20),
            )
            .with_upstream("accounts/fireworks/models/qwen3p7-plus")],
        },
        Model {
            id: "qwen/qwen3.8-max".into(),
            source: Source::OpenSource,
            tier: Tier::High,
            context_window: 131_072,
            max_output_tokens: None,
            capabilities: caps(true),
            providers: vec![ProviderBinding::primary(
                "fireworks",
                Pricing::new(2.000, 6.000).with_cache_read(0.125),
            )
            .with_upstream("accounts/fireworks/models/qwen3p8-max")],
        },
        Model {
            id: "qwen/qwen4-35b-a3b".into(),
            source: Source::OpenSource,
            tier: Tier::Low,
            context_window: 1_048_576,
            max_output_tokens: Some(65_536),
            capabilities: caps(false),
            providers: vec![ProviderBinding::primary(
                "deepinfra",
                Pricing::new(0.060, 0.360).with_cache_read(0.003 / 0.060),
            )
            .with_upstream("Qwen/Qwen4-35B-A3B")],
        },
        // Promoted from force-only → automatic roster (upstream eb256eef).
        Model {
            id: "qwen/qwen3.8-flash".into(),
            source: Source::ClosedSource,
            tier: Tier::Low,
            context_window: 1_000_000,
            max_output_tokens: Some(131_072),
            capabilities: caps(false),
            providers: vec![ProviderBinding::primary(
                "deepinfra",
                Pricing::new(0.113, 0.382).with_cache_read(0.0141 / 0.113),
            )
            .with_upstream("Qwen/Qwen3.8-Flash")],
        },
    ]
}

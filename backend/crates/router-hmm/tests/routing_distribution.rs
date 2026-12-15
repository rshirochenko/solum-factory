//! Mirrors upstream `distribution_test.go` (commit `1f9373563d2f`) against Solum catalog fixtures.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use router_core::{
    Boundary, Capabilities, Catalog, Model, Pricing, ProviderBinding, RouteError, Source, Tier,
};
use router_hmm::{
    routing_distribution, routing_distribution_with_options, ArmIndices, Cluster,
    DistributionOptions, Harness, Ranking, Roster, SchemaVersion,
};

#[derive(Clone, Default)]
struct FixtureCatalog {
    models: Vec<Model>,
}

impl Catalog for FixtureCatalog {
    fn models(&self) -> &[Model] {
        &self.models
    }
}

fn model(id: &str, source: Source, force: bool, providers: Vec<ProviderBinding>) -> Model {
    Model {
        id: id.into(),
        source,
        tier: Tier::Low,
        context_window: 128_000,
        max_output_tokens: None,
        capabilities: Capabilities {
            supports_images: true,
            supports_tools: true,
            requires_signed_tool_history: false,
            force_model_only: force,
        },
        providers,
    }
}

fn binding(provider: &str, input: f64) -> ProviderBinding {
    ProviderBinding::primary(provider, Pricing::new(input, input * 4.0))
}

fn ranking_low() -> Ranking {
    Ranking {
        alpha: HashMap::from([("low".into(), 0.4)]),
        alpha_min: HashMap::from([("low".into(), 0.05)]),
        alpha_max: HashMap::from([("low".into(), 0.8)]),
        quality_bias_neutral: 0.7,
    }
}

#[test]
fn routing_distribution_uses_live_preference_scorer() {
    let catalog = FixtureCatalog {
        models: vec![
            model(
                "gpt-4.1-nano",
                Source::ClosedSource,
                false,
                vec![binding("openai", 0.10)],
            ),
            model(
                "claude-haiku-4-5",
                Source::ClosedSource,
                false,
                vec![binding("anthropic", 1.0)],
            ),
        ],
    };
    let roster = Roster {
        schema_version: SchemaVersion::v7(),
        ranking: ranking_low(),
        clusters: HashMap::from([(
            "low".into(),
            Cluster {
                arms: vec![
                    "openai/gpt-4.1-nano".into(),
                    "anthropic/claude-haiku-4-5".into(),
                ],
                arm_scores: HashMap::from([
                    ("openai/gpt-4.1-nano".into(), 30.0),
                    ("anthropic/claude-haiku-4-5".into(), 25.0),
                ]),
                arm_indices: HashMap::from([
                    (
                        "openai/gpt-4.1-nano".into(),
                        ArmIndices {
                            wii: 90.0,
                            wpi: 10.0,
                        },
                    ),
                    (
                        "anthropic/claude-haiku-4-5".into(),
                        ArmIndices {
                            wii: 55.0,
                            wpi: 0.0,
                        },
                    ),
                ]),
                ..Cluster::default()
            },
        )]),
    };

    let points = routing_distribution(&catalog, &roster, 3, HashSet::new(), HashSet::new())
        .expect("distribution");
    assert_eq!(points.len(), 3);
    assert_eq!(points[0].models.len(), 1);
    assert_eq!(points[2].models.len(), 1);
    assert_ne!(points[0].models[0].model, points[2].models[0].model);
    assert!((points[0].models[0].share - 1.0).abs() < 1e-9);
    assert!(points[0].projected_cost_per_1k_input_usd > 0.0);
    // Grid endpoints and midpoint quality bias (kills i/(n-1) arithmetic mutants).
    assert!((points[0].quality_bias - 0.0).abs() < 1e-12);
    assert!((points[1].quality_bias - 0.5).abs() < 1e-12);
    assert!((points[2].quality_bias - 1.0).abs() < 1e-12);
    // Low bias prefers the cheaper / lower-WII arm (claude-haiku); cost is input/1000.
    assert_eq!(points[0].models[0].model, "claude-haiku-4-5");
    assert!((points[0].projected_cost_per_1k_input_usd - 0.001).abs() < 1e-9);
    assert_eq!(points[2].models[0].model, "gpt-4.1-nano");
    assert!((points[2].projected_cost_per_1k_input_usd - 0.0001).abs() < 1e-9);

    let mut compiled = roster.clone();
    compiled.schema_version = SchemaVersion::policy_v1();
    let compiled_points =
        routing_distribution(&catalog, &compiled, 3, HashSet::new(), HashSet::new())
            .expect("compiled");
    assert_eq!(points, compiled_points);
}

#[test]
fn routing_distribution_honors_exclusions() {
    let catalog = FixtureCatalog {
        models: vec![
            model(
                "gpt-4.1-nano",
                Source::ClosedSource,
                false,
                vec![binding("openai", 0.10)],
            ),
            model(
                "claude-haiku-4-5",
                Source::ClosedSource,
                false,
                vec![binding("anthropic", 1.0)],
            ),
        ],
    };
    let roster = Roster {
        schema_version: SchemaVersion::v7(),
        ranking: ranking_low(),
        clusters: HashMap::from([(
            "low".into(),
            Cluster {
                arms: vec![
                    "openai/gpt-4.1-nano".into(),
                    "anthropic/claude-haiku-4-5".into(),
                ],
                arm_scores: HashMap::from([
                    ("openai/gpt-4.1-nano".into(), 30.0),
                    ("anthropic/claude-haiku-4-5".into(), 25.0),
                ]),
                arm_indices: HashMap::from([
                    (
                        "openai/gpt-4.1-nano".into(),
                        ArmIndices {
                            wii: 90.0,
                            wpi: 10.0,
                        },
                    ),
                    (
                        "anthropic/claude-haiku-4-5".into(),
                        ArmIndices {
                            wii: 55.0,
                            wpi: 0.0,
                        },
                    ),
                ]),
                ..Cluster::default()
            },
        )]),
    };

    let points = routing_distribution(
        &catalog,
        &roster,
        2,
        HashSet::from(["gpt-4.1-nano".into()]),
        HashSet::new(),
    )
    .expect("distribution");
    for point in points {
        assert_eq!(point.models.len(), 1);
        assert_ne!(point.models[0].model, "gpt-4.1-nano");
    }
}

#[test]
fn routing_distribution_weights_buckets_and_harness_mix() {
    let catalog = FixtureCatalog {
        models: vec![
            model(
                "gpt-4.1-nano",
                Source::ClosedSource,
                false,
                vec![binding("openai", 0.10)],
            ),
            model(
                "gpt-4.1",
                Source::ClosedSource,
                false,
                vec![binding("openai", 2.0)],
            ),
            model(
                "gpt-5",
                Source::ClosedSource,
                false,
                vec![binding("openai", 2.5)],
            ),
            model(
                "claude-haiku-4-5",
                Source::ClosedSource,
                false,
                vec![binding("anthropic", 1.0)],
            ),
            model(
                "claude-sonnet-4-5",
                Source::ClosedSource,
                false,
                vec![binding("anthropic", 3.0)],
            ),
            model(
                "claude-opus-4-5",
                Source::ClosedSource,
                false,
                vec![binding("anthropic", 5.0)],
            ),
        ],
    };
    let roster = Roster {
        schema_version: SchemaVersion::v7(),
        ranking: Ranking {
            alpha: HashMap::from([
                ("low".into(), 0.4),
                ("medium".into(), 0.65),
                ("high".into(), 0.85),
                ("maximum".into(), 0.95),
            ]),
            alpha_min: HashMap::from([
                ("low".into(), 0.05),
                ("medium".into(), 0.25),
                ("high".into(), 0.6),
                ("maximum".into(), 0.85),
            ]),
            alpha_max: HashMap::from([
                ("low".into(), 0.8),
                ("medium".into(), 0.92),
                ("high".into(), 0.98),
                ("maximum".into(), 0.995),
            ]),
            quality_bias_neutral: 0.7,
        },
        clusters: HashMap::from([
            (
                "low".into(),
                Cluster {
                    arms: vec!["openai/gpt-4.1-nano".into()],
                    arms_by_harness: HashMap::from([(
                        Harness::claude_code(),
                        vec!["anthropic/claude-haiku-4-5".into()],
                    )]),
                    ..Cluster::default()
                },
            ),
            (
                "medium".into(),
                Cluster {
                    arms: vec!["openai/gpt-4.1".into()],
                    arms_by_harness: HashMap::from([(
                        Harness::claude_code(),
                        vec!["anthropic/claude-sonnet-4-5".into()],
                    )]),
                    ..Cluster::default()
                },
            ),
            (
                "high".into(),
                Cluster {
                    arms: vec!["openai/gpt-5".into()],
                    arms_by_harness: HashMap::from([(
                        Harness::claude_code(),
                        vec!["anthropic/claude-opus-4-5".into()],
                    )]),
                    ..Cluster::default()
                },
            ),
            (
                "maximum".into(),
                Cluster {
                    arms: vec!["openai/gpt-5".into()],
                    arms_by_harness: HashMap::from([(
                        Harness::claude_code(),
                        vec!["anthropic/claude-opus-4-5".into()],
                    )]),
                    ..Cluster::default()
                },
            ),
        ]),
    };

    let points = routing_distribution(&catalog, &roster, 2, HashSet::new(), HashSet::new())
        .expect("distribution");
    assert_eq!(points.len(), 2);
    let shares: HashMap<_, _> = points[0]
        .models
        .iter()
        .map(|s| (s.model.as_str(), s.share))
        .collect();
    assert!(shares["gpt-5"] > 0.25);
    assert!(shares["claude-opus-4-5"] > 0.10);
    assert!(shares["claude-sonnet-4-5"] > 0.10);
    assert!(shares["claude-haiku-4-5"] > 0.08);
    let total = shares["gpt-5"]
        + shares["gpt-4.1"]
        + shares["gpt-4.1-nano"]
        + shares["claude-opus-4-5"]
        + shares["claude-sonnet-4-5"]
        + shares["claude-haiku-4-5"];
    assert!((total - 1.0).abs() < 1e-6);
}

#[test]
fn routing_distribution_filters_force_model_only_fallback_provider_and_plan_boundary() {
    let catalog = FixtureCatalog {
        models: vec![
            model(
                "force-only-model",
                Source::ClosedSource,
                true,
                vec![binding("openai", 1.0)],
            ),
            model(
                "claude-haiku-4-5",
                Source::ClosedSource,
                false,
                vec![binding("anthropic", 1.0)],
            ),
            model(
                "open-flash",
                Source::OpenSource,
                false,
                vec![
                    binding("makora", 0.20),
                    binding("anthropic", 0.25), // fallback after primary excluded
                ],
            ),
        ],
    };
    let roster = Roster {
        schema_version: SchemaVersion::v7(),
        ranking: Ranking::default(),
        clusters: HashMap::from([(
            "low".into(),
            Cluster {
                arms: vec![
                    "force-only-model".into(),
                    "claude-haiku-4-5".into(),
                    "open-flash".into(),
                ],
                ..Cluster::default()
            },
        )]),
    };

    let points = routing_distribution(&catalog, &roster, 2, HashSet::new(), HashSet::new())
        .expect("distribution");
    assert_eq!(points[0].models[0].model, "claude-haiku-4-5");

    let max_points = routing_distribution_with_options(
        &catalog,
        &roster,
        2,
        DistributionOptions {
            excluded_providers: HashSet::from(["makora".into()]),
            boundary: Boundary::max_open_source_only(),
            ..DistributionOptions::default()
        },
    )
    .expect("open-source boundary");
    assert_eq!(max_points[0].models.len(), 1);
    assert_eq!(max_points[0].models[0].model, "open-flash");
}

#[test]
fn routing_distribution_automatic_exclusion_soft_fallback() {
    let catalog = FixtureCatalog {
        models: vec![
            model(
                "glm-flash",
                Source::OpenSource,
                false,
                vec![binding("anthropic", 0.30)],
            ),
            model(
                "open-flash",
                Source::OpenSource,
                false,
                vec![binding("anthropic", 0.20)],
            ),
        ],
    };
    let roster = Roster {
        schema_version: SchemaVersion::v7(),
        ranking: Ranking::default(),
        clusters: HashMap::from([
            (
                "low".into(),
                Cluster {
                    arms: vec!["glm-flash".into(), "open-flash".into()],
                    ..Cluster::default()
                },
            ),
            (
                "high".into(),
                Cluster {
                    arms: vec!["glm-flash".into()],
                    ..Cluster::default()
                },
            ),
        ]),
    };

    let points = routing_distribution_with_options(
        &catalog,
        &roster,
        2,
        DistributionOptions {
            automatic_excluded_models: HashSet::from(["glm-flash".into()]),
            ..DistributionOptions::default()
        },
    )
    .expect("hard-eligible remains");
    assert_eq!(points[0].models.len(), 1);
    assert_eq!(points[0].models[0].model, "open-flash");
    assert!((points[0].models[0].share - 1.0).abs() < 1e-9);

    let fallback = routing_distribution_with_options(
        &catalog,
        &roster,
        2,
        DistributionOptions {
            excluded_models: HashSet::from(["open-flash".into()]),
            automatic_excluded_models: HashSet::from(["glm-flash".into()]),
            ..DistributionOptions::default()
        },
    )
    .expect("soft fallback");
    assert_eq!(fallback[0].models.len(), 1);
    assert_eq!(fallback[0].models[0].model, "glm-flash");
    assert!((fallback[0].models[0].share - 1.0).abs() < 1e-9);
}

#[test]
fn routing_distribution_empty_allowlist_openrouter_denial_and_mixed_custom_clusters() {
    let catalog = FixtureCatalog {
        models: vec![
            model(
                "claude-haiku-4-5",
                Source::ClosedSource,
                false,
                vec![binding("anthropic", 1.0)],
            ),
            model(
                "claude-sonnet-4-5",
                Source::ClosedSource,
                false,
                vec![binding("anthropic", 3.0)],
            ),
            model(
                "claude-opus-4-5",
                Source::ClosedSource,
                false,
                vec![binding("anthropic", 5.0)],
            ),
            model(
                "gpt-4.1-nano",
                Source::ClosedSource,
                false,
                vec![binding("openai", 0.10)],
            ),
            model(
                "open-flash",
                Source::OpenSource,
                false,
                vec![binding("makora", 0.20), binding("openrouter", 0.15)],
            ),
        ],
    };
    let roster = Roster {
        schema_version: SchemaVersion::v7(),
        ranking: Ranking::default(),
        clusters: HashMap::from([
            (
                "low".into(),
                Cluster {
                    arms: vec!["claude-haiku-4-5".into()],
                    ..Cluster::default()
                },
            ),
            (
                "medium".into(),
                Cluster {
                    arms: vec!["claude-sonnet-4-5".into()],
                    ..Cluster::default()
                },
            ),
            (
                "high".into(),
                Cluster {
                    arms: vec!["claude-opus-4-5".into()],
                    ..Cluster::default()
                },
            ),
            (
                "custom".into(),
                Cluster {
                    arms: vec!["gpt-4.1-nano".into()],
                    ..Cluster::default()
                },
            ),
        ]),
    };

    let err = routing_distribution_with_options(
        &catalog,
        &roster,
        2,
        DistributionOptions {
            allowed_models: Some(HashSet::new()),
            ..DistributionOptions::default()
        },
    )
    .expect_err("empty allowlist");
    assert_eq!(err, RouteError::NoEligibleProvider);

    let openrouter_only = Roster {
        schema_version: SchemaVersion::v7(),
        ranking: Ranking::default(),
        clusters: HashMap::from([(
            "low".into(),
            Cluster {
                arms: vec!["open-flash".into()],
                ..Cluster::default()
            },
        )]),
    };
    let err = routing_distribution_with_options(
        &catalog,
        &openrouter_only,
        2,
        DistributionOptions {
            excluded_providers: HashSet::from(["makora".into()]),
            ..DistributionOptions::default()
        },
    )
    .expect_err("openrouter denied");
    assert_eq!(err, RouteError::NoEligibleProvider);

    let points = routing_distribution(&catalog, &roster, 2, HashSet::new(), HashSet::new())
        .expect("mixed clusters");
    let shares: HashMap<_, _> = points[0]
        .models
        .iter()
        .map(|s| (s.model.as_str(), s.share))
        .collect();
    assert!(
        shares["gpt-4.1-nano"] < 0.30,
        "custom cluster must not dominate snapshot clusters"
    );
    assert!(shares["gpt-4.1-nano"] > 0.20);
}

#[test]
fn roster_from_catalog_builds_tier_clusters() {
    let catalog = router_core::StaticCatalog;
    let roster = router_hmm::roster_from_catalog(&catalog);
    assert!(roster.clusters.contains_key("low"));
    assert!(roster.clusters.contains_key("medium"));
    assert!(roster.clusters.contains_key("high"));
    // Alpha curves must be present for every populated tier (kills deleted match arms).
    assert!((roster.ranking.alpha["low"] - 0.4).abs() < 1e-12);
    assert!((roster.ranking.alpha_min["low"] - 0.05).abs() < 1e-12);
    assert!((roster.ranking.alpha_max["low"] - 0.8).abs() < 1e-12);
    assert!((roster.ranking.alpha["medium"] - 0.65).abs() < 1e-12);
    assert!((roster.ranking.alpha_min["medium"] - 0.25).abs() < 1e-12);
    assert!((roster.ranking.alpha["high"] - 0.85).abs() < 1e-12);
    assert!(!roster.clusters["low"].arms.is_empty());
    assert!(!roster.clusters["medium"].arms.is_empty());
    assert!(!roster.clusters["high"].arms.is_empty());
    let _ = Arc::new(roster);
}

#[test]
fn grid_n_defaults_and_rejects_one() {
    let catalog = FixtureCatalog {
        models: vec![model(
            "claude-haiku-4-5",
            Source::ClosedSource,
            false,
            vec![binding("anthropic", 1.0)],
        )],
    };
    let roster = Roster {
        schema_version: SchemaVersion::v7(),
        ranking: Ranking::default(),
        clusters: HashMap::from([(
            "low".into(),
            Cluster {
                arms: vec!["claude-haiku-4-5".into()],
                ..Cluster::default()
            },
        )]),
    };
    let default_grid =
        routing_distribution(&catalog, &roster, 0, HashSet::new(), HashSet::new()).unwrap();
    assert_eq!(default_grid.len(), 21);
    let err = routing_distribution(&catalog, &roster, 1, HashSet::new(), HashSet::new())
        .expect_err("grid 1");
    assert!(matches!(err, RouteError::InvalidKnobs(_)));
}

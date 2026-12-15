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

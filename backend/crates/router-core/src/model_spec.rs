//! Model quirk registry (upstream `internal/router/model.go` Solum subset).
//!
//! Tracks Anthropic/OpenAI emission quirks that are independent of the routing
//! catalog [`crate::Capabilities`] flags (images/tools/…). Lookup is by model
//! id with optional date-suffix stripping.

use std::collections::HashSet;
use std::sync::OnceLock;

/// Capability quirks that affect request emission / translation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelCapability {
    /// `temperature` / `top_p` / `top_k` are rejected (or non-default values are).
    SamplingParamsUnsupported,
    /// Setting both `temperature` and `top_p` returns 400; keep temperature.
    TemperatureOrTopP,
    /// Trailing assistant turn (prefill) is accepted.
    AssistantPrefill,
    /// Adaptive thinking / effort controls.
    AdaptiveThinking,
    /// Extended thinking with budget tokens.
    ExtendedThinking,
    /// Extended context window quirks.
    ExtendedContext,
    /// Effort level `xhigh` is accepted.
    XhighEffort,
    /// Top-level server-side `fallbacks` field is accepted.
    ServerSideFallback,
    /// Forced `tool_choice` must be downgraded to auto.
    AutoToolChoiceOnly,
    /// Stop sequences are rejected.
    RejectsStopSequences,
    /// OpenAI-style reasoning controls.
    Reasoning,
}

/// Discrete reasoning-effort support for a model (upstream `ReasoningCapabilities`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReasoningCapabilities {
    /// Offered effort levels, lowest first (`low`, `medium`, `high`, …).
    pub levels: Vec<&'static str>,
    /// Model accepts an explicit thinking-token budget.
    pub supports_budget: bool,
    /// Reasoning cannot be disabled; the lowest offered level is the floor.
    pub always_on: bool,
}

/// Spec for one model id (capability set + optional reasoning metadata).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelSpec {
    capabilities: HashSet<ModelCapability>,
    reasoning: ReasoningCapabilities,
}

impl ModelSpec {
    /// Build a spec from the given capability list.
    pub fn new(caps: impl IntoIterator<Item = ModelCapability>) -> Self {
        Self {
            capabilities: caps.into_iter().collect(),
            reasoning: ReasoningCapabilities::default(),
        }
    }

    /// Build a spec with reasoning metadata (upstream `NewSpecWithReasoning`).
    pub fn with_reasoning(
        reasoning: ReasoningCapabilities,
        caps: impl IntoIterator<Item = ModelCapability>,
    ) -> Self {
        Self {
            capabilities: caps.into_iter().collect(),
            reasoning,
        }
    }

    /// True when this model advertises `cap`.
    pub fn supports(&self, cap: ModelCapability) -> bool {
        self.capabilities.contains(&cap)
    }

    /// Reasoning-effort metadata for this model (empty when unsupported).
    pub fn reasoning(&self) -> ReasoningCapabilities {
        self.reasoning.clone()
    }
}

/// Look up quirks for `model`, stripping a trailing `-YYYYMMDD` / `-YYYY-MM-DD`
/// date suffix when the exact id is missing (mirrors upstream `Lookup`).
pub fn lookup(model: &str) -> ModelSpec {
    let registry = registry();
    if let Some(spec) = registry.get(model) {
        return spec.clone();
    }
    let base = strip_date_suffix(model);
    if base != model {
        if let Some(spec) = registry.get(base) {
            return spec.clone();
        }
    }
    ModelSpec::default()
}

/// Strip a trailing Anthropic-style date suffix from a model id.
///
/// Matches upstream `-\d{4}-?\d{2}-?\d{2}$` without pulling in the regex crate.
pub fn strip_date_suffix(model: &str) -> &str {
    if let Some(stripped) = strip_suffixed_date(model, true) {
        return stripped;
    }
    if let Some(stripped) = strip_suffixed_date(model, false) {
        return stripped;
    }
    model
}

fn strip_suffixed_date(model: &str, dashed: bool) -> Option<&str> {
    let suffix_len = if dashed { 11 } else { 9 };
    if model.len() <= suffix_len {
        return None;
    }
    let start = model.len() - suffix_len;
    let suffix = &model[start..];
    if !suffix.starts_with('-') {
        return None;
    }
    let digits = &suffix[1..];
    if dashed {
        // YYYY-MM-DD
        let b = digits.as_bytes();
        if b.len() != 10 {
            return None;
        }
        if !b[0..4].iter().all(u8::is_ascii_digit) {
            return None;
        }
        if b[4] != b'-' {
            return None;
        }
        if !b[5..7].iter().all(u8::is_ascii_digit) {
            return None;
        }
        if b[7] != b'-' {
            return None;
        }
        if !b[8..10].iter().all(u8::is_ascii_digit) {
            return None;
        }
    } else {
        if digits.len() != 8 {
            return None;
        }
        if !digits.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
    }
    Some(&model[..start])
}

fn registry() -> &'static std::collections::HashMap<&'static str, ModelSpec> {
    static REGISTRY: OnceLock<std::collections::HashMap<&'static str, ModelSpec>> = OnceLock::new();
    REGISTRY.get_or_init(build_registry)
}

fn build_registry() -> std::collections::HashMap<&'static str, ModelSpec> {
    use ModelCapability::*;

    let anthropic_adaptive = ModelSpec::new([AdaptiveThinking, ExtendedContext, TemperatureOrTopP]);
    let anthropic_sonnet5 =
        ModelSpec::new([AdaptiveThinking, ExtendedContext, SamplingParamsUnsupported]);
    let anthropic_adaptive_xhigh = ModelSpec::new([
        AdaptiveThinking,
        ExtendedContext,
        XhighEffort,
        SamplingParamsUnsupported,
    ]);
    let anthropic_adaptive_fallback = ModelSpec::new([
        AdaptiveThinking,
        ExtendedContext,
        XhighEffort,
        ServerSideFallback,
        SamplingParamsUnsupported,
    ]);
    let anthropic_adaptive_fallback_auto_tools = ModelSpec::new([
        AdaptiveThinking,
        ExtendedContext,
        XhighEffort,
        ServerSideFallback,
        AutoToolChoiceOnly,
        SamplingParamsUnsupported,
    ]);
    let anthropic_extended =
        ModelSpec::new([ExtendedThinking, AssistantPrefill, TemperatureOrTopP]);

    // OpenAI / Gemini specs needed by minimal-effort clamping (upstream model.go).
    let openai_reasoning = ModelSpec::with_reasoning(
        ReasoningCapabilities {
            levels: vec!["low", "medium", "high"],
            supports_budget: true,
            always_on: false,
        },
        [Reasoning, RejectsStopSequences],
    );
    let openai6 = ModelSpec::with_reasoning(
        ReasoningCapabilities {
            levels: vec!["low", "medium", "high", "xhigh", "max"],
            supports_budget: true,
            always_on: false,
        },
        [Reasoning, RejectsStopSequences, XhighEffort],
    );
    let gpt_54_pro = ModelSpec::with_reasoning(
        ReasoningCapabilities {
            levels: vec!["medium", "high", "xhigh"],
            supports_budget: false,
            always_on: true,
        },
        [Reasoning, RejectsStopSequences, XhighEffort],
    );
    let google3_base = ModelSpec::with_reasoning(
        ReasoningCapabilities {
            levels: vec!["low", "medium", "high"],
            supports_budget: false,
            always_on: true,
        },
        [],
    );
    let anthropic_fable5 = ModelSpec::new([
        AdaptiveThinking,
        ExtendedContext,
        XhighEffort,
        ServerSideFallback,
        SamplingParamsUnsupported,
    ]);
    let anthropic_fable52 = ModelSpec::new([
        AdaptiveThinking,
        ExtendedContext,
        XhighEffort,
        ServerSideFallback,
        AutoToolChoiceOnly,
        SamplingParamsUnsupported,
    ]);

    let mut map = std::collections::HashMap::new();

    // Current Claude models that reject sampling knobs entirely.
    map.insert("claude-fable-5", anthropic_fable5.clone());
    map.insert("claude-fable-5-2", anthropic_fable52.clone());
    map.insert("claude-mythos-5-2", anthropic_fable52);
    map.insert(
        "claude-opus-5-5",
        ModelSpec::new([
            AdaptiveThinking,
            ExtendedContext,
            XhighEffort,
            ServerSideFallback,
            AutoToolChoiceOnly,
            SamplingParamsUnsupported,
        ]),
    );
    map.insert("claude-sonnet-5-5", anthropic_adaptive_fallback_auto_tools);
    map.insert("claude-opus-5", anthropic_adaptive_fallback);
    map.insert("claude-opus-4-8", anthropic_adaptive_xhigh.clone());
    map.insert("claude-opus-4-7", anthropic_adaptive_xhigh);
    map.insert("claude-sonnet-5", anthropic_sonnet5);
    map.insert(
        "claude-haiku-5-5",
        ModelSpec::new([
            AdaptiveThinking,
            ExtendedContext,
            XhighEffort,
            ServerSideFallback,
            SamplingParamsUnsupported,
        ]),
    );

    // Earlier Claude 4 models: still sample, but reject temperature+top_p together.
    map.insert("claude-sonnet-4-6", anthropic_adaptive.clone());
    map.insert("claude-opus-4-6", anthropic_adaptive);
    map.insert("claude-haiku-4-5", anthropic_extended.clone());
    map.insert("claude-opus-4-5", anthropic_extended.clone());
    map.insert("claude-opus-4-1", anthropic_extended.clone());
    map.insert("claude-opus-4-0", anthropic_extended);
    map.insert(
        "claude-sonnet-4-5",
        ModelSpec::new([AssistantPrefill, TemperatureOrTopP]),
    );
    map.insert(
        "claude-sonnet-4-0",
        ModelSpec::new([AssistantPrefill, TemperatureOrTopP]),
    );

    // OpenAI-compatible open models (upstream `openAICompatBase` / eb256eef).
    map.insert("qwen/qwen3.8-flash", ModelSpec::default());
    map.insert("qwen/qwen3.8-max", ModelSpec::default());

    map.insert("gpt-6-sol", openai6);
    map.insert("gpt-5.5", openai_reasoning);
    map.insert("gpt-5.4-pro", gpt_54_pro);
    map.insert("gemini-3.1-pro-preview", google3_base);

    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_marks_opus_5_5_sampling_unsupported() {
        let spec = lookup("claude-opus-5-5");
        assert!(spec.supports(ModelCapability::SamplingParamsUnsupported));
        assert!(!spec.supports(ModelCapability::TemperatureOrTopP));
    }

    #[test]
    fn lookup_marks_sonnet_4_5_temperature_or_top_p() {
        let spec = lookup("claude-sonnet-4-5");
        assert!(spec.supports(ModelCapability::TemperatureOrTopP));
        assert!(!spec.supports(ModelCapability::SamplingParamsUnsupported));
    }

    #[test]
    fn lookup_strips_date_suffix_for_known_base() {
        // Exact base id is registered; date-suffixed variant falls back after strip
        // only when the stripped form matches a registry key.
        assert!(lookup("claude-sonnet-4-5-20250514").supports(ModelCapability::TemperatureOrTopP));
        assert!(lookup("claude-sonnet-4-5-2025-05-14").supports(ModelCapability::TemperatureOrTopP));
    }

    #[test]
    fn unknown_model_has_empty_spec() {
        let spec = lookup("totally-unknown-model");
        assert_eq!(spec, ModelSpec::default());
        assert!(!spec.supports(ModelCapability::SamplingParamsUnsupported));
        assert!(!spec.supports(ModelCapability::TemperatureOrTopP));
    }

    #[test]
    fn strip_date_suffix_handles_dashed_and_compact() {
        assert_eq!(
            strip_date_suffix("claude-sonnet-4-5-2025-05-14"),
            "claude-sonnet-4-5"
        );
        assert_eq!(
            strip_date_suffix("claude-sonnet-4-5-20250514"),
            "claude-sonnet-4-5"
        );
        assert_eq!(strip_date_suffix("claude-sonnet-4-5"), "claude-sonnet-4-5");
    }

    #[test]
    fn strip_date_suffix_rejects_short_and_non_date_tails() {
        assert_eq!(strip_date_suffix(""), "");
        assert_eq!(strip_date_suffix("short"), "short");
        assert_eq!(strip_date_suffix("-20250514"), "-20250514"); // no base left
        assert_eq!(strip_date_suffix("x-20250514"), "x");
        // Non-digit / wrong separators must not strip.
        assert_eq!(
            strip_date_suffix("claude-sonnet-4-5-202X-05-14"),
            "claude-sonnet-4-5-202X-05-14"
        );
        assert_eq!(
            strip_date_suffix("claude-sonnet-4-5-2025X05-14"),
            "claude-sonnet-4-5-2025X05-14"
        );
        assert_eq!(
            strip_date_suffix("claude-sonnet-4-5-2025-0X-14"),
            "claude-sonnet-4-5-2025-0X-14"
        );
        assert_eq!(
            strip_date_suffix("claude-sonnet-4-5-2025-05-1X"),
            "claude-sonnet-4-5-2025-05-1X"
        );
        assert_eq!(
            strip_date_suffix("claude-sonnet-4-5-2025/05/14"),
            "claude-sonnet-4-5-2025/05/14"
        );
        assert_eq!(
            strip_date_suffix("claude-sonnet-4-5-2025051X"),
            "claude-sonnet-4-5-2025051X"
        );
        assert_eq!(
            strip_date_suffix("claude-sonnet-4-5-2025051"),
            "claude-sonnet-4-5-2025051"
        );
    }

    #[test]
    fn model_spec_new_records_only_listed_caps() {
        let spec = ModelSpec::new([ModelCapability::TemperatureOrTopP]);
        assert!(spec.supports(ModelCapability::TemperatureOrTopP));
        assert!(!spec.supports(ModelCapability::SamplingParamsUnsupported));
        assert_ne!(spec, ModelSpec::default());
    }

    #[test]
    fn lookup_openai_gemini_reasoning_levels() {
        assert_eq!(
            lookup("gpt-6-sol").reasoning().levels,
            vec!["low", "medium", "high", "xhigh", "max"]
        );
        assert_eq!(
            lookup("gpt-5.5").reasoning().levels,
            vec!["low", "medium", "high"]
        );
        let pro = lookup("gpt-5.4-pro").reasoning();
        assert_eq!(pro.levels, vec!["medium", "high", "xhigh"]);
        assert!(pro.always_on);
        let gemini = lookup("gemini-3.1-pro-preview").reasoning();
        assert_eq!(gemini.levels, vec!["low", "medium", "high"]);
        assert!(gemini.always_on);
    }
}

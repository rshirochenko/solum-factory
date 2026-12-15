//! Model emission quirks surfaced to the serving turn loop.
//!
//! Sampling-param scrubbing itself lives in `router-translate`; serving re-exports
//! the quirk registry so force / pin / cost-gate paths can reason about Claude
//! models that reject temperature/top_p/top_k (upstream `0e270e15`).

pub use router_core::{lookup_model_spec, strip_date_suffix, ModelCapability, ModelSpec};

/// True when Anthropic would reject all sampling knobs for `model`.
pub fn rejects_sampling_params(model: &str) -> bool {
    lookup_model_spec(model).supports(ModelCapability::SamplingParamsUnsupported)
}

/// True when Anthropic rejects temperature and top_p together for `model`.
pub fn temperature_or_top_p_only(model: &str) -> bool {
    lookup_model_spec(model).supports(ModelCapability::TemperatureOrTopP)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_claude_4_models_use_temperature_or_top_p() {
        for model in [
            "claude-haiku-4-5",
            "claude-sonnet-4-5",
            "claude-sonnet-4-6",
            "claude-opus-4-5",
            "claude-opus-4-6",
        ] {
            assert!(
                temperature_or_top_p_only(model),
                "{model} should keep temperature-or-top_p"
            );
            assert!(
                !rejects_sampling_params(model),
                "{model} should still accept sampling"
            );
        }
    }

    #[test]
    fn current_claude_5_models_reject_sampling() {
        for model in [
            "claude-fable-5",
            "claude-opus-5-5",
            "claude-opus-5",
            "claude-opus-4-8",
            "claude-opus-4-7",
            "claude-sonnet-5-5",
            "claude-sonnet-5",
            "claude-haiku-5-5",
        ] {
            assert!(
                rejects_sampling_params(model),
                "{model} should drop sampling params"
            );
            assert!(
                !temperature_or_top_p_only(model),
                "{model} drops all sampling; not temperature-or-top_p"
            );
        }
    }

    #[test]
    fn unknown_and_openai_models_have_no_claude_sampling_quirks() {
        for model in ["totally-unknown-model", "gpt-4.1", "gpt-5"] {
            assert!(!rejects_sampling_params(model), "{model}");
            assert!(!temperature_or_top_p_only(model), "{model}");
        }
    }
}

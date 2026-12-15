//! Claude / Anthropic sampling-param scrubbing (upstream `anthropic_sampling.go`).
//!
//! Anthropic returns 400 when `temperature` / `top_p` / `top_k` reach models that
//! advertise [`ModelCapability::SamplingParamsUnsupported`], and when both
//! `temperature` and `top_p` are set on models with
//! [`ModelCapability::TemperatureOrTopP`].

use router_core::{lookup_model_spec, ModelCapability, ModelSpec};

use crate::anthropic::AnthropicMessagesRequest;

/// Sampling keys Anthropic may reject depending on the target model.
pub const ANTHROPIC_SAMPLING_PARAMS: &[&str] = &["temperature", "top_p", "top_k"];

/// Apply Claude sampling-param quirks to an Anthropic Messages request in place.
///
/// - `SamplingParamsUnsupported`: clear temperature, top_p, and top_k.
/// - `TemperatureOrTopP` with both temperature and top_p set: keep temperature,
///   drop top_p (top_k is left alone).
pub fn apply_anthropic_sampling(req: &mut AnthropicMessagesRequest, capabilities: &ModelSpec) {
    if capabilities.supports(ModelCapability::SamplingParamsUnsupported) {
        req.temperature = None;
        req.top_p = None;
        req.top_k = None;
        return;
    }
    if drops_top_p_for_temperature(req, capabilities) {
        req.top_p = None;
    }
}

/// Look up quirks for `model` and scrub `req` in place.
pub fn apply_anthropic_sampling_for_model(req: &mut AnthropicMessagesRequest, model: &str) {
    let spec = lookup_model_spec(model);
    apply_anthropic_sampling(req, &spec);
}

/// Keys that would be rejected / dropped for this body + capability set.
///
/// Mirrors upstream `rejectedSamplingParams` (used for passthrough DeleteKeys).
pub fn rejected_sampling_params(
    req: &AnthropicMessagesRequest,
    capabilities: &ModelSpec,
) -> Vec<&'static str> {
    if capabilities.supports(ModelCapability::SamplingParamsUnsupported) {
        let mut keys = Vec::new();
        if req.temperature.is_some() {
            keys.push("temperature");
        }
        if req.top_p.is_some() {
            keys.push("top_p");
        }
        if req.top_k.is_some() {
            keys.push("top_k");
        }
        return keys;
    }
    if drops_top_p_for_temperature(req, capabilities) {
        return vec!["top_p"];
    }
    Vec::new()
}

fn drops_top_p_for_temperature(req: &AnthropicMessagesRequest, capabilities: &ModelSpec) -> bool {
    capabilities.supports(ModelCapability::TemperatureOrTopP)
        && req.temperature.is_some()
        && req.top_p.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_core::ModelCapability;

    fn sample_req() -> AnthropicMessagesRequest {
        AnthropicMessagesRequest {
            model: Some("claude-opus-5-5".into()),
            messages: Vec::new(),
            temperature: Some(0.4),
            top_p: Some(0.8),
            top_k: Some(12),
            ..AnthropicMessagesRequest::default()
        }
    }

    #[test]
    fn unsupported_clears_all_sampling_params() {
        let mut req = sample_req();
        let spec = ModelSpec::new([ModelCapability::SamplingParamsUnsupported]);
        apply_anthropic_sampling(&mut req, &spec);
        assert!(req.temperature.is_none());
        assert!(req.top_p.is_none());
        assert!(req.top_k.is_none());
    }

    #[test]
    fn temperature_or_top_p_keeps_temperature_drops_top_p() {
        let mut req = sample_req();
        let spec = ModelSpec::new([ModelCapability::TemperatureOrTopP]);
        apply_anthropic_sampling(&mut req, &spec);
        assert_eq!(req.temperature, Some(0.4));
        assert!(req.top_p.is_none());
        assert_eq!(req.top_k, Some(12));
    }

    #[test]
    fn temperature_or_top_p_keeps_top_p_alone() {
        let mut req = sample_req();
        req.temperature = None;
        let spec = ModelSpec::new([ModelCapability::TemperatureOrTopP]);
        apply_anthropic_sampling(&mut req, &spec);
        assert!(req.temperature.is_none());
        assert_eq!(req.top_p, Some(0.8));
    }
}

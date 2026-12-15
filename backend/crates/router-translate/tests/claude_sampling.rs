//! Cross-format Claude sampling-param scrubbing (upstream #3225 / 0e270e15).

use router_core::lookup_model_spec;
use router_translate::{
    apply_anthropic_sampling_for_model, openai_to_anthropic_request, AnthropicMessagesRequest,
    OpenAiChatMessage, OpenAiChatRequest, OpenAiMessageContent, OpenAiToAnthropicOptions,
};

/// Anthropic rejects temperature, top_p and top_k with a 400 on these models
/// (Sonnet 5, Sonnet 5.5 and Haiku 5.5 reject any non-default value, so leaving
/// the field out matches what they accept).
const CLAUDE_WITHOUT_SAMPLING: &[&str] = &[
    "claude-fable-5",
    "claude-opus-5-5",
    "claude-opus-5",
    "claude-opus-4-8",
    "claude-opus-4-7",
    "claude-sonnet-5-5",
    "claude-sonnet-5",
    "claude-haiku-5-5",
];

/// Earlier Claude 4 models still sample, but reject temperature + top_p together.
const CLAUDE_TEMPERATURE_OR_TOP_P: &[&str] = &[
    "claude-opus-4-6",
    "claude-sonnet-4-6",
    "claude-haiku-4-5",
    "claude-opus-4-5",
    "claude-sonnet-4-5",
    "claude-opus-4-1",
    "claude-opus-4-0",
    "claude-sonnet-4-0",
];

fn openai_body_with_sampling() -> OpenAiChatRequest {
    OpenAiChatRequest {
        model: Some("gpt-4.1".into()),
        messages: vec![OpenAiChatMessage {
            role: "user".into(),
            content: Some(OpenAiMessageContent::Text("hi".into())),
            tool_calls: None,
            tool_call_id: None,
            name: None,
            reasoning_content: None,
        }],
        temperature: Some(0.4),
        top_p: Some(0.8),
        ..OpenAiChatRequest::default()
    }
}

fn anthropic_body_with_sampling(model: &str) -> AnthropicMessagesRequest {
    AnthropicMessagesRequest {
        model: Some(model.into()),
        messages: vec![router_translate::AnthropicMessage {
            role: "user".into(),
            content: router_translate::AnthropicMessageContent::Text("hi".into()),
        }],
        max_tokens: Some(64),
        temperature: Some(0.4),
        top_p: Some(0.8),
        top_k: Some(12),
        ..AnthropicMessagesRequest::default()
    }
}

#[test]
fn openai_to_anthropic_omits_rejected_sampling_params() {
    let body = openai_body_with_sampling();
    for model in CLAUDE_WITHOUT_SAMPLING {
        let out = openai_to_anthropic_request(
            &body,
            &OpenAiToAnthropicOptions {
                target_model: Some((*model).into()),
                capabilities: None,
            },
        )
        .expect("translate");
        assert!(
            out.temperature.is_none(),
            "{model}: temperature should be dropped"
        );
        assert!(out.top_p.is_none(), "{model}: top_p should be dropped");
        assert!(out.top_k.is_none(), "{model}: top_k should be dropped");
    }
}

#[test]
fn anthropic_passthrough_omits_rejected_sampling_params() {
    for model in CLAUDE_WITHOUT_SAMPLING {
        let mut req = anthropic_body_with_sampling(model);
        apply_anthropic_sampling_for_model(&mut req, model);
        assert!(
            req.temperature.is_none(),
            "{model}: temperature should be dropped"
        );
        assert!(req.top_p.is_none(), "{model}: top_p should be dropped");
        assert!(req.top_k.is_none(), "{model}: top_k should be dropped");
    }
}

#[test]
fn claude_keeps_temperature_over_top_p() {
    for model in CLAUDE_TEMPERATURE_OR_TOP_P {
        let body = openai_body_with_sampling();
        let out = openai_to_anthropic_request(
            &body,
            &OpenAiToAnthropicOptions {
                target_model: Some((*model).into()),
                capabilities: Some(lookup_model_spec(model)),
            },
        )
        .expect("translate");
        assert_eq!(out.temperature, Some(0.4), "{model}");
        assert!(out.top_p.is_none(), "{model}: top_p dropped when both set");

        let mut ant = anthropic_body_with_sampling(model);
        apply_anthropic_sampling_for_model(&mut ant, model);
        assert_eq!(ant.temperature, Some(0.4), "{model}");
        assert!(ant.top_p.is_none(), "{model}");
        assert_eq!(ant.top_k, Some(12), "{model}: top_k kept");

        // top_p only — left alone
        let mut top_p_only = anthropic_body_with_sampling(model);
        top_p_only.temperature = None;
        apply_anthropic_sampling_for_model(&mut top_p_only, model);
        assert!(top_p_only.temperature.is_none(), "{model}");
        assert_eq!(top_p_only.top_p, Some(0.8), "{model}");

        // temperature only — left alone
        let temp_only = openai_body_with_sampling();
        let mut temp_only = temp_only;
        temp_only.top_p = None;
        let out = openai_to_anthropic_request(
            &temp_only,
            &OpenAiToAnthropicOptions {
                target_model: Some((*model).into()),
                capabilities: None,
            },
        )
        .expect("translate");
        assert_eq!(out.temperature, Some(0.4), "{model}");
        assert!(out.top_p.is_none(), "{model}");
    }
}

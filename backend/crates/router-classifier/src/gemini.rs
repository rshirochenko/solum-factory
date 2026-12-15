//! Gemini request feature extraction for in-process classification.
//!
//! Upstream stores `classifyLastMessageGemini` in `internal/translate`; Solum
//! exposes the same last-kind rewrite here so routing/HMM callers can treat a
//! model-role tool-result turn as `tool_result` rather than `assistant`
//! (weave-os/router@d634538 / issue #147).

use serde_json::Value;

use crate::client::ClassifyRequest;
use router_translate::{
    gemini_last_kind, gemini_routing_prompt_facts, GeminiLastKind, GeminiRoutingPromptFacts,
};

/// Re-export for callers that only depend on `router-classifier`.
pub use router_translate::GeminiLastKind as GeminiMessageKind;

/// Classify the last Gemini content entry (`assistant` / `tool_result` / `user_prompt`).
pub fn classify_gemini_last_kind(body: &Value) -> Option<&'static str> {
    gemini_last_kind(body).map(GeminiLastKind::as_str)
}

/// Build a [`ClassifyRequest`] from a Gemini generateContent body.
///
/// Uses translated routing prompt facts; `tool_count` prefers declared tools
/// when present, otherwise falls back to assistant tool-call count.
pub fn classify_request_from_gemini(body: &Value) -> ClassifyRequest {
    let facts = gemini_routing_prompt_facts(body);
    classify_request_from_gemini_facts(body, &facts)
}

fn classify_request_from_gemini_facts(
    body: &Value,
    facts: &GeminiRoutingPromptFacts,
) -> ClassifyRequest {
    let declared_tools = count_gemini_declared_tools(body);
    ClassifyRequest {
        prompt: facts.prompt_text.clone(),
        message_count: facts.message_count,
        tool_count: if declared_tools > 0 {
            declared_tools
        } else {
            facts.assistant_tool_call_count
        },
        has_images: facts.has_images,
    }
}

fn count_gemini_declared_tools(body: &Value) -> u32 {
    let Some(tools) = body.get("tools").and_then(Value::as_array) else {
        return 0;
    };
    let mut count = 0u32;
    for tool in tools {
        let decls = tool
            .get("functionDeclarations")
            .or_else(|| tool.get("function_declarations"))
            .and_then(Value::as_array);
        if let Some(decls) = decls {
            count = count.saturating_add(decls.len() as u32);
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const AGY_MODEL_ROLE_TOOL_RESULT: &str = r#"{
      "contents":[
        {"role":"user","parts":[{"text":"read CONTRIBUTING.md"}]},
        {"role":"model","parts":[{"functionCall":{"id":"call-1","name":"read_file","args":{"path":"CONTRIBUTING.md"}}}]},
        {"role":"model","parts":[{"functionResponse":{"id":"call-1","name":"read_file","response":{"output":"Showing lines 1-2 of 254"}}}]}
      ]
    }"#;

    #[test]
    fn model_role_tool_result_last_kind_is_tool_result() {
        let body: Value = serde_json::from_str(AGY_MODEL_ROLE_TOOL_RESULT).unwrap();
        assert_eq!(classify_gemini_last_kind(&body), Some("tool_result"));
    }

    #[test]
    fn model_role_mixed_turn_stays_assistant() {
        let body = json!({
            "contents":[{
                "role":"model",
                "parts":[
                    {"text":"checking"},
                    {"functionResponse":{"id":"call-1","name":"read_file","response":{"output":"ok"}}}
                ]
            }]
        });
        assert_eq!(classify_gemini_last_kind(&body), Some("assistant"));
    }

    #[test]
    fn classify_request_counts_messages_and_prompt() {
        let body: Value = serde_json::from_str(AGY_MODEL_ROLE_TOOL_RESULT).unwrap();
        let req = classify_request_from_gemini(&body);
        assert_eq!(req.message_count, 3);
        assert!(req.prompt.contains("read CONTRIBUTING.md"));
        // No `tools` declarations → fall back to assistant functionCall count.
        assert_eq!(req.tool_count, 1);
        assert!(!req.has_images);
    }

    #[test]
    fn classify_request_prefers_declared_tools_over_assistant_calls() {
        // Two declarations, zero in-conversation tool calls: tool_count must be
        // the declaration count (kills >/< and constant-return mutants on
        // count_gemini_declared_tools / classify_request_from_gemini_facts).
        let body = json!({
            "contents":[{"role":"user","parts":[{"text":"hi"}]}],
            "tools":[{
                "functionDeclarations":[
                    {"name":"read_file","parameters":{"type":"object"}},
                    {"name":"write_file","parameters":{"type":"object"}}
                ]
            }]
        });
        let req = classify_request_from_gemini(&body);
        assert_eq!(req.message_count, 1);
        assert_eq!(req.tool_count, 2);
        assert_eq!(count_gemini_declared_tools(&body), 2);
        assert_eq!(
            gemini_routing_prompt_facts(&body).assistant_tool_call_count,
            0
        );
    }

    #[test]
    fn classify_request_counts_snake_case_function_declarations() {
        let body = json!({
            "contents":[{"role":"user","parts":[{"text":"hi"}]}],
            "tools":[{
                "function_declarations":[
                    {"name":"a"},
                    {"name":"b"},
                    {"name":"c"}
                ]
            }]
        });
        assert_eq!(count_gemini_declared_tools(&body), 3);
        assert_eq!(classify_request_from_gemini(&body).tool_count, 3);
    }

    #[test]
    fn count_declared_tools_is_zero_without_tools_array() {
        let body: Value = serde_json::from_str(AGY_MODEL_ROLE_TOOL_RESULT).unwrap();
        assert_eq!(count_gemini_declared_tools(&body), 0);
        let with_empty = json!({"contents":[], "tools":[]});
        assert_eq!(count_gemini_declared_tools(&with_empty), 0);
    }
}

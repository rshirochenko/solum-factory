//! Parallel Anthropic tool_result call-order emit (upstream #3310).

use router_translate::{anthropic_to_openai_request, AnthropicToOpenAiOptions};
use serde_json::json;

#[test]
fn anthropic_tool_results_emitted_in_call_order() {
    let req = serde_json::from_value(json!({
        "model": "claude-sonnet-5-5",
        "max_tokens": 100,
        "messages": [
            {"role": "user", "content": "look up alpha, beta and gamma"},
            {"role": "assistant", "content": [
                {"type": "tool_use", "id": "toolu_a", "name": "lookup", "input": {"key": "alpha"}},
                {"type": "tool_use", "id": "toolu_b", "name": "lookup", "input": {"key": "beta"}},
                {"type": "tool_use", "id": "toolu_c", "name": "lookup", "input": {"key": "gamma"}}
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "toolu_c", "content": "3"},
                {"type": "tool_result", "tool_use_id": "toolu_a", "content": "1"},
                {"type": "tool_result", "tool_use_id": "toolu_b", "content": "2"},
                {"type": "text", "text": "now answer"}
            ]}
        ]
    }))
    .expect("request");

    let out = anthropic_to_openai_request(
        &req,
        &AnthropicToOpenAiOptions {
            target_model: Some("gpt-4.1-mini".into()),
            ..Default::default()
        },
    )
    .expect("translate");

    let tool_contents: Vec<&str> = out
        .messages
        .iter()
        .filter(|m| m.role == "tool")
        .filter_map(|m| match m.content.as_ref()? {
            router_translate::OpenAiMessageContent::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(tool_contents, ["1", "2", "3"]);
}

#[test]
fn repeated_tool_use_ids_keep_call_positions() {
    let req = serde_json::from_value(json!({
        "model": "claude-sonnet-5-5",
        "max_tokens": 100,
        "messages": [
            {"role": "user", "content": "go"},
            {"role": "assistant", "content": [
                {"type": "tool_use", "id": "toolu_a", "name": "lookup", "input": {}},
                {"type": "tool_use", "id": "toolu_b", "name": "lookup", "input": {}},
                {"type": "tool_use", "id": "toolu_a", "name": "lookup", "input": {}}
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "toolu_a", "content": "1"},
                {"type": "tool_result", "tool_use_id": "toolu_b", "content": "2"},
                {"type": "tool_result", "tool_use_id": "toolu_a", "content": "3"}
            ]}
        ]
    }))
    .expect("request");

    let out = anthropic_to_openai_request(&req, &AnthropicToOpenAiOptions::default()).expect("ok");
    let tool_contents: Vec<&str> = out
        .messages
        .iter()
        .filter(|m| m.role == "tool")
        .filter_map(|m| match m.content.as_ref()? {
            router_translate::OpenAiMessageContent::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(tool_contents, ["1", "2", "3"]);
}

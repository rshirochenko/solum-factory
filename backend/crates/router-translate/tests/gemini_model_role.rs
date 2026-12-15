//! Upstream weave-os/router@d634538 — preserve Gemini functionResponse under model role.

use router_translate::{
    gemini_conversation_messages, gemini_ends_with_user_prompt, gemini_escalation_role_for_content,
    gemini_last_kind, gemini_last_user_message, gemini_to_openai_chat, gemini_to_openai_chat_body,
    openai_to_anthropic_request, EscalationRole, GeminiLastKind, OpenAiMessageContent,
    OpenAiToAnthropicOptions, ERR_GEMINI_CACHED_CONTENT,
};
use serde_json::{json, Value};

const AGY_MODEL_ROLE_FUNCTION_RESPONSE: &str = r#"{
  "model":"gemini-3.1-pro-preview",
  "contents":[
    {"role":"user","parts":[{"text":"read CONTRIBUTING.md"}]},
    {"role":"model","parts":[{"functionCall":{"id":"c28f0887-fbdb-4700-a55e-d743632398d3","name":"read_file","args":{"path":"CONTRIBUTING.md"}}}]},
    {"role":"model","parts":[{"functionResponse":{"id":"c28f0887-fbdb-4700-a55e-d743632398d3","name":"read_file","response":{"output":"Showing lines 1-2 of 254"}}}]}
  ]
}"#;

const AGY_MODEL_ROLE_SNAKE_CASE: &str = r#"{
  "model":"gemini-3.1-pro-preview",
  "contents":[
    {"role":"user","parts":[{"text":"read CONTRIBUTING.md"}]},
    {"role":"model","parts":[{"function_call":{"id":"c28f0887-fbdb-4700-a55e-d743632398d3","name":"read_file","args":{"path":"CONTRIBUTING.md"}}}]},
    {"role":"model","parts":[{"function_response":{"id":"c28f0887-fbdb-4700-a55e-d743632398d3","name":"read_file","response":{"output":"Showing lines 1-2 of 254"}}}]}
  ]
}"#;

const AGY_MODEL_ROLE_TOOL_RESULT: &str = r#"{
  "contents":[
    {"role":"user","parts":[{"text":"read CONTRIBUTING.md"}]},
    {"role":"model","parts":[{"functionCall":{"id":"call-1","name":"read_file","args":{"path":"CONTRIBUTING.md"}}}]},
    {"role":"model","parts":[{"functionResponse":{"id":"call-1","name":"read_file","response":{"output":"Showing lines 1-2 of 254"}}}]}
  ]
}"#;

const AGY_MODEL_ROLE_THOUGHT_TOOL_RESULT: &str = r#"{
  "contents":[
    {"role":"user","parts":[{"text":"read CONTRIBUTING.md"}]},
    {"role":"model","parts":[
      {"text":"hidden reasoning","thought":true},
      {"functionResponse":{"id":"call-1","name":"read_file","response":{"output":"Showing lines 1-2 of 254"}}}
    ]}
  ]
}"#;

fn tool_content_json(msg: &router_translate::OpenAiChatMessage) -> Value {
    match msg.content.as_ref().expect("tool content") {
        OpenAiMessageContent::Text(s) => serde_json::from_str(s).expect("tool content json"),
        other => panic!("expected text content, got {other:?}"),
    }
}

#[test]
fn gemini_to_openai_keeps_model_role_function_response() {
    let body: Value = serde_json::from_str(AGY_MODEL_ROLE_FUNCTION_RESPONSE).unwrap();
    let got = gemini_to_openai_chat(&body).unwrap();
    assert_eq!(got.messages.len(), 3);
    assert_eq!(got.messages[0].role, "user");
    assert_eq!(got.messages[1].role, "assistant");
    let call = &got.messages[1].tool_calls.as_ref().unwrap()[0];
    assert_eq!(call.id, "c28f0887-fbdb-4700-a55e-d743632398d3");
    assert_eq!(call.function.name, "read_file");
    assert_eq!(got.messages[2].role, "tool");
    assert_eq!(
        got.messages[2].tool_call_id.as_deref(),
        Some("c28f0887-fbdb-4700-a55e-d743632398d3")
    );
    assert_eq!(
        tool_content_json(&got.messages[2]),
        json!({"output":"Showing lines 1-2 of 254"})
    );
}

#[test]
fn gemini_to_openai_keeps_model_role_snake_case_function_response() {
    let body: Value = serde_json::from_str(AGY_MODEL_ROLE_SNAKE_CASE).unwrap();
    let got = gemini_to_openai_chat(&body).unwrap();
    assert_eq!(got.messages.len(), 3);
    assert_eq!(got.messages[1].role, "assistant");
    assert_eq!(
        got.messages[1].tool_calls.as_ref().unwrap()[0].id,
        "c28f0887-fbdb-4700-a55e-d743632398d3"
    );
    assert_eq!(got.messages[2].role, "tool");
    assert_eq!(
        tool_content_json(&got.messages[2]),
        json!({"output":"Showing lines 1-2 of 254"})
    );
}

#[test]
fn gemini_to_openai_keeps_model_role_function_response_with_mixed_content() {
    let body = json!({
        "contents":[{
            "role":"model",
            "parts":[
                {"text":"checking"},
                {"functionCall":{"id":"call-1","name":"read_file","args":{}}},
                {"functionResponse":{"id":"call-1","name":"read_file","response":{"output":"ok"}}}
            ]
        }]
    });
    let got = gemini_to_openai_chat(&body).unwrap();
    assert_eq!(got.messages.len(), 2);
    assert_eq!(got.messages[0].role, "assistant");
    match got.messages[0].content.as_ref().unwrap() {
        OpenAiMessageContent::Text(t) => assert_eq!(t, "checking"),
        _ => panic!("expected text"),
    }
    assert_eq!(got.messages[0].tool_calls.as_ref().unwrap()[0].id, "call-1");
    assert_eq!(got.messages[1].role, "tool");
    assert_eq!(got.messages[1].tool_call_id.as_deref(), Some("call-1"));
    assert_eq!(tool_content_json(&got.messages[1]), json!({"output":"ok"}));
}

#[test]
fn gemini_to_openai_keeps_tool_result_adjacent_to_its_call() {
    let body = json!({
        "contents":[
            {"role":"model","parts":[{"functionCall":{"id":"call-1","name":"read_file","args":{}}}]},
            {"role":"model","parts":[
                {"text":"checking"},
                {"functionResponse":{"id":"call-1","name":"read_file","response":{"output":"ok"}}}
            ]}
        ]
    });
    let got = gemini_to_openai_chat(&body).unwrap();
    assert_eq!(got.messages.len(), 3);
    assert_eq!(got.messages[0].role, "assistant");
    assert_eq!(got.messages[0].tool_calls.as_ref().unwrap()[0].id, "call-1");
    assert_eq!(got.messages[1].role, "tool");
    assert_eq!(got.messages[1].tool_call_id.as_deref(), Some("call-1"));
    assert_eq!(tool_content_json(&got.messages[1]), json!({"output":"ok"}));
    assert_eq!(got.messages[2].role, "assistant");
    match got.messages[2].content.as_ref().unwrap() {
        OpenAiMessageContent::Text(t) => assert_eq!(t, "checking"),
        _ => panic!("expected text"),
    }
}

#[test]
fn gemini_to_openai_body_round_trips_json() {
    let bytes = gemini_to_openai_chat_body(AGY_MODEL_ROLE_FUNCTION_RESPONSE.as_bytes()).unwrap();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v["messages"].as_array().unwrap().len(), 3);
    assert_eq!(v["messages"][2]["role"], "tool");
}

#[test]
fn gemini_to_anthropic_via_openai_keeps_model_role_function_response() {
    let body: Value = serde_json::from_str(AGY_MODEL_ROLE_FUNCTION_RESPONSE).unwrap();
    let openai = gemini_to_openai_chat(&body).unwrap();
    let anthropic = openai_to_anthropic_request(&openai, &OpenAiToAnthropicOptions::default())
        .expect("openai→anthropic");
    assert_eq!(anthropic.messages.len(), 3);
    assert_eq!(anthropic.messages[1].role, "assistant");
    assert_eq!(anthropic.messages[2].role, "user");
}

#[test]
fn cached_content_requires_native() {
    let body = json!({"cachedContent": "projects/x/cachedContents/y", "contents": []});
    let err = gemini_to_openai_chat(&body).unwrap_err();
    assert!(err.to_string().contains(ERR_GEMINI_CACHED_CONTENT));
}

#[test]
fn routing_features_model_role_tool_result() {
    let body: Value = serde_json::from_str(AGY_MODEL_ROLE_TOOL_RESULT).unwrap();
    assert_eq!(gemini_last_kind(&body), Some(GeminiLastKind::ToolResult));
}

#[test]
fn last_user_message_model_role_tool_result() {
    let body: Value = serde_json::from_str(AGY_MODEL_ROLE_TOOL_RESULT).unwrap();
    let info = gemini_last_user_message(&body);
    assert!(info.has_tool_result);
    assert_eq!(info.tool_result_count, 1);
    assert!(info.tool_result_bytes > 0);
    assert!(!info.has_text);
}

#[test]
fn ends_with_user_prompt_model_role_tool_result() {
    let body: Value = serde_json::from_str(AGY_MODEL_ROLE_TOOL_RESULT).unwrap();
    assert!(!gemini_ends_with_user_prompt(&body));
}

#[test]
fn conversation_messages_model_role_tool_result() {
    let body: Value = serde_json::from_str(AGY_MODEL_ROLE_TOOL_RESULT).unwrap();
    let messages = gemini_conversation_messages(&body);
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0].role, "user");
    assert_eq!(messages[0].text, "read CONTRIBUTING.md");
    assert_eq!(messages[1].role, "assistant");
    assert_eq!(messages[1].tool_calls.len(), 1);
    assert_eq!(messages[2].role, "user");
    assert!(messages[2].text.is_empty());
    assert_eq!(messages[2].tool_results.len(), 1);
    assert_eq!(messages[2].tool_results[0].tool_use_id, "read_file");
    assert!(messages[2].tool_results[0]
        .text
        .contains("Showing lines 1-2 of 254"));
}

#[test]
fn escalation_role_model_role_tool_result() {
    let body: Value = serde_json::from_str(AGY_MODEL_ROLE_TOOL_RESULT).unwrap();
    let contents = body["contents"].as_array().unwrap();
    assert_eq!(
        gemini_escalation_role_for_content(&contents[0]),
        EscalationRole::User
    );
    assert_eq!(
        gemini_escalation_role_for_content(&contents[1]),
        EscalationRole::Assistant
    );
    assert_eq!(
        gemini_escalation_role_for_content(&contents[2]),
        EscalationRole::Tool
    );
}

#[test]
fn routing_features_model_role_mixed_turn_stays_assistant() {
    let body = json!({
        "contents":[{
            "role":"model",
            "parts":[
                {"text":"checking"},
                {"functionResponse":{"id":"call-1","name":"read_file","response":{"output":"ok"}}}
            ]
        }]
    });
    assert_eq!(gemini_last_kind(&body), Some(GeminiLastKind::Assistant));
}

#[test]
fn conversation_messages_model_role_mixed_turn_stays_assistant() {
    let body = json!({
        "contents":[{
            "role":"model",
            "parts":[
                {"text":"checking"},
                {"functionResponse":{"id":"call-1","name":"read_file","response":{"output":"ok"}}}
            ]
        }]
    });
    let messages = gemini_conversation_messages(&body);
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].role, "assistant");
    assert_eq!(messages[0].text, "checking");
    assert_eq!(messages[0].tool_results.len(), 1);
}

#[test]
fn conversation_messages_thought_text_never_becomes_user_text() {
    let body: Value = serde_json::from_str(AGY_MODEL_ROLE_THOUGHT_TOOL_RESULT).unwrap();
    let messages = gemini_conversation_messages(&body);
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1].role, "user");
    assert!(messages[1].text.is_empty());
    assert!(!messages[1].text.contains("hidden reasoning"));
    assert_eq!(messages[1].tool_results.len(), 1);
}

#[test]
fn last_user_message_thought_text_never_becomes_user_text() {
    let body: Value = serde_json::from_str(AGY_MODEL_ROLE_THOUGHT_TOOL_RESULT).unwrap();
    let info = gemini_last_user_message(&body);
    assert!(info.has_tool_result);
    assert_eq!(info.tool_result_count, 1);
    assert!(!info.has_text);
    assert!(!info.text.contains("hidden reasoning"));
}

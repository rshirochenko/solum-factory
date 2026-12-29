use router_translate::{
    anthropic_event_to_openai_chunks, anthropic_to_openai_request, anthropic_to_openai_response,
    openai_chunk_to_anthropic_events, openai_to_anthropic_request, openai_to_anthropic_response,
    strictify_openai_schema, AnthropicMessagesRequest, AnthropicMessagesResponse,
    AnthropicStreamEvent, AnthropicToOpenAiOptions, AnthropicToOpenAiStreamState, OpenAiChatChunk,
    OpenAiChatRequest, OpenAiChatResponse, OpenAiToAnthropicOptions, OpenAiToAnthropicStreamState,
};
use serde_json::{json, Value};

fn fixture(name: &str) -> Value {
    // Embed fixtures at compile time so core-crate tests stay free of std::fs IO.
    let raw = match name {
        "anthropic_text_request.json" => {
            include_str!("fixtures/anthropic_text_request.json")
        }
        "openai_text_request_expected.json" => {
            include_str!("fixtures/openai_text_request_expected.json")
        }
        "anthropic_tool_request.json" => include_str!("fixtures/anthropic_tool_request.json"),
        "openai_tool_request_expected.json" => {
            include_str!("fixtures/openai_tool_request_expected.json")
        }
        "openai_multi_tool_request.json" => {
            include_str!("fixtures/openai_multi_tool_request.json")
        }
        "anthropic_multi_tool_request_expected.json" => {
            include_str!("fixtures/anthropic_multi_tool_request_expected.json")
        }
        "anthropic_text_response.json" => include_str!("fixtures/anthropic_text_response.json"),
        "openai_text_response_expected.json" => {
            include_str!("fixtures/openai_text_response_expected.json")
        }
        "openai_tool_response.json" => include_str!("fixtures/openai_tool_response.json"),
        "anthropic_tool_response_expected.json" => {
            include_str!("fixtures/anthropic_tool_response_expected.json")
        }
        "strictify_optional.json" => include_str!("fixtures/strictify_optional.json"),
        "strictify_optional_expected.json" => {
            include_str!("fixtures/strictify_optional_expected.json")
        }
        "strictify_constraints.json" => include_str!("fixtures/strictify_constraints.json"),
        "stream_anthropic_events.json" => include_str!("fixtures/stream_anthropic_events.json"),
        other => panic!("unknown fixture {other}"),
    };
    serde_json::from_str(raw).unwrap_or_else(|e| panic!("parse {name}: {e}"))
}

fn assert_json_subset(actual: &Value, expected: &Value, path: &str) {
    match (actual, expected) {
        (Value::Object(a), Value::Object(e)) => {
            for (k, ev) in e {
                let av = a
                    .get(k)
                    .unwrap_or_else(|| panic!("missing {path}.{k} in actual={actual}"));
                assert_json_subset(av, ev, &format!("{path}.{k}"));
            }
        }
        (Value::Array(a), Value::Array(e)) => {
            assert_eq!(
                a.len(),
                e.len(),
                "array length mismatch at {path}: actual={actual} expected={expected}"
            );
            for (i, (av, ev)) in a.iter().zip(e.iter()).enumerate() {
                assert_json_subset(av, ev, &format!("{path}[{i}]"));
            }
        }
        (Value::String(a), Value::String(e)) if looks_like_json_object(e) => {
            let a_v: Value = serde_json::from_str(a)
                .unwrap_or_else(|err| panic!("actual string at {path} not json: {err}"));
            let e_v: Value = serde_json::from_str(e)
                .unwrap_or_else(|err| panic!("expected string at {path} not json: {err}"));
            assert_json_subset(&a_v, &e_v, path);
        }
        _ => assert_eq!(actual, expected, "value mismatch at {path}"),
    }
}

fn looks_like_json_object(s: &str) -> bool {
    let t = s.trim();
    t.starts_with('{') && t.ends_with('}')
}

#[test]
fn golden_anthropic_to_openai_text_request() {
    let input: AnthropicMessagesRequest =
        serde_json::from_value(fixture("anthropic_text_request.json")).unwrap();
    let out = anthropic_to_openai_request(&input, &AnthropicToOpenAiOptions::default()).unwrap();
    let actual = serde_json::to_value(&out).unwrap();
    let expected = fixture("openai_text_request_expected.json");
    assert_json_subset(&actual, &expected, "$");
}

#[test]
fn golden_anthropic_to_openai_tool_request() {
    let input: AnthropicMessagesRequest =
        serde_json::from_value(fixture("anthropic_tool_request.json")).unwrap();
    let out = anthropic_to_openai_request(&input, &AnthropicToOpenAiOptions::default()).unwrap();
    let actual = serde_json::to_value(&out).unwrap();
    let expected = fixture("openai_tool_request_expected.json");
    assert_json_subset(&actual, &expected, "$");
}

#[test]
fn golden_openai_to_anthropic_multi_tool_request() {
    let input: OpenAiChatRequest =
        serde_json::from_value(fixture("openai_multi_tool_request.json")).unwrap();
    let out = openai_to_anthropic_request(&input, &OpenAiToAnthropicOptions::default()).unwrap();
    let actual = serde_json::to_value(&out).unwrap();
    let expected = fixture("anthropic_multi_tool_request_expected.json");
    assert_json_subset(&actual, &expected, "$");
}

#[test]
fn golden_anthropic_to_openai_text_response() {
    let input: AnthropicMessagesResponse =
        serde_json::from_value(fixture("anthropic_text_response.json")).unwrap();
    let out = anthropic_to_openai_response(&input, Some("claude-sonnet-4-20250514")).unwrap();
    let actual = serde_json::to_value(&out).unwrap();
    let expected = fixture("openai_text_response_expected.json");
    assert_json_subset(&actual, &expected, "$");
}

#[test]
fn golden_openai_to_anthropic_tool_response() {
    let input: OpenAiChatResponse =
        serde_json::from_value(fixture("openai_tool_response.json")).unwrap();
    let out = openai_to_anthropic_response(&input, Some("gpt-4")).unwrap();
    let actual = serde_json::to_value(&out).unwrap();
    let expected = fixture("anthropic_tool_response_expected.json");
    assert_json_subset(&actual, &expected, "$");
}

#[test]
fn golden_openai_promotes_stop_reason_when_tool_calls_present() {
    let body = json!({
        "id": "chatcmpl-glm",
        "object": "chat.completion",
        "model": "z-ai/glm-5.1",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_glm",
                    "type": "function",
                    "function": { "name": "Read", "arguments": "{\"path\":\"a.go\"}" }
                }]
            },
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 40, "completion_tokens": 20, "total_tokens": 60 }
    });
    let input: OpenAiChatResponse = serde_json::from_value(body).unwrap();
    let out = openai_to_anthropic_response(&input, Some("z-ai/glm-5.1")).unwrap();
    assert_eq!(out.stop_reason.as_deref(), Some("tool_use"));
}

#[test]
fn golden_stop_reason_mapping_round_trip() {
    let cases = [
        ("end_turn", "stop"),
        ("max_tokens", "length"),
        ("stop_sequence", "stop"),
    ];
    for (anthropic, openai) in cases {
        let body = json!({
            "id": "x",
            "type": "message",
            "role": "assistant",
            "model": "m",
            "content": [{ "type": "text", "text": "hi" }],
            "stop_reason": anthropic
        });
        let input: AnthropicMessagesResponse = serde_json::from_value(body).unwrap();
        let out = anthropic_to_openai_response(&input, Some("m")).unwrap();
        assert_eq!(
            out.choices[0].finish_reason.as_deref(),
            Some(openai),
            "anthropic {anthropic} → openai {openai}"
        );
    }
}

#[test]
fn golden_strictify_optional() {
    let schema = fixture("strictify_optional.json");
    let out = strictify_openai_schema(&schema).expect("strictify");
    let expected = fixture("strictify_optional_expected.json");
    assert_json_subset(&out, &expected, "$");
}

#[test]
fn golden_strictify_constraints_move_to_description() {
    let schema = fixture("strictify_constraints.json");
    let out = strictify_openai_schema(&schema).expect("strictify");
    assert_eq!(out["additionalProperties"], false);
    let props = out["properties"].as_object().unwrap();
    let pf = &props["pattern_field"];
    assert!(pf.get("pattern").is_none());
    let desc = pf["description"].as_str().unwrap();
    assert!(desc.contains("letters"));
    assert!(desc.contains("pattern: ^a+$"));
    let bounded = &props["bounded"];
    assert!(bounded.get("minimum").is_none());
    assert!(bounded.get("maximum").is_none());
    let bdesc = bounded["description"].as_str().unwrap();
    assert!(bdesc.contains("minimum: 1"));
    assert!(bdesc.contains("maximum: 10"));
}

#[test]
fn golden_strictify_bails_on_unsupported() {
    let cases = [
        json!({ "type": "string" }),
        json!({
            "type": "object",
            "properties": {
                "x": { "oneOf": [{ "type": "string" }, { "type": "integer" }] }
            },
            "required": ["x"]
        }),
        json!({
            "type": "object",
            "properties": {
                "value": { "type": "array", "description": "vals" }
            },
            "required": ["value"]
        }),
        json!({
            "type": "object",
            "unevaluatedProperties": false,
            "properties": { "x": { "type": "string" } },
            "required": ["x"]
        }),
    ];
    for schema in cases {
        assert!(
            strictify_openai_schema(&schema).is_none(),
            "expected bail for {schema}"
        );
    }
}

#[test]
fn golden_stream_anthropic_to_openai_tool_flow() {
    let events: Vec<AnthropicStreamEvent> =
        serde_json::from_value(fixture("stream_anthropic_events.json")).unwrap();
    let mut state = AnthropicToOpenAiStreamState::default();
    state.created = 1;
    state.model = "claude-sonnet-4-20250514".into();
    let mut chunks = Vec::new();
    for event in &events {
        chunks.extend(anthropic_event_to_openai_chunks(&mut state, event).unwrap());
    }

    assert!(!chunks.is_empty());
    assert_eq!(chunks[0].object, "chat.completion.chunk");
    assert_eq!(
        chunks[0].choices[0].delta.role.as_deref(),
        Some("assistant")
    );

    let text = chunks
        .iter()
        .find_map(|c| c.choices[0].delta.content.clone().filter(|s| !s.is_empty()));
    assert_eq!(text.as_deref(), Some("Hello"));

    let tool_start = chunks.iter().find(|c| {
        c.choices[0]
            .delta
            .tool_calls
            .as_ref()
            .and_then(|t| t.first())
            .and_then(|t| t.function.as_ref())
            .and_then(|f| f.name.as_ref())
            .is_some()
    });
    assert!(tool_start.is_some(), "expected tool call start chunk");

    let tool_args = chunks.iter().find_map(|c| {
        c.choices[0]
            .delta
            .tool_calls
            .as_ref()
            .and_then(|t| t.first())
            .and_then(|t| t.function.as_ref())
            .and_then(|f| f.arguments.clone())
            .filter(|a| a.contains("main.go"))
    });
    assert!(tool_args.is_some(), "expected accumulated tool arguments");

    let finish = chunks
        .iter()
        .rev()
        .find_map(|c| c.choices[0].finish_reason.clone());
    assert_eq!(finish.as_deref(), Some("tool_calls"));
}

#[test]
fn golden_stream_openai_to_anthropic_text() {
    let chunks = vec![
        OpenAiChatChunk {
            id: "chatcmpl-1".into(),
            object: "chat.completion.chunk".into(),
            created: Some(1),
            model: "gpt-4".into(),
            choices: vec![router_translate::OpenAiChunkChoice {
                index: 0,
                delta: router_translate::OpenAiDelta {
                    role: Some("assistant".into()),
                    content: Some(String::new()),
                    ..Default::default()
                },
                finish_reason: None,
            }],
            usage: None,
            ..Default::default()
        },
        OpenAiChatChunk {
            id: "chatcmpl-1".into(),
            object: "chat.completion.chunk".into(),
            created: Some(1),
            model: "gpt-4".into(),
            choices: vec![router_translate::OpenAiChunkChoice {
                index: 0,
                delta: router_translate::OpenAiDelta {
                    content: Some("Hi".into()),
                    ..Default::default()
                },
                finish_reason: None,
            }],
            usage: None,
            ..Default::default()
        },
        OpenAiChatChunk {
            id: "chatcmpl-1".into(),
            object: "chat.completion.chunk".into(),
            created: Some(1),
            model: "gpt-4".into(),
            choices: vec![router_translate::OpenAiChunkChoice {
                index: 0,
                delta: router_translate::OpenAiDelta::default(),
                finish_reason: Some("stop".into()),
            }],
            usage: Some(router_translate::OpenAiUsage {
                prompt_tokens: 5,
                completion_tokens: 1,
                total_tokens: 6,
                ..Default::default()
            }),
            ..Default::default()
        },
    ];

    let mut state = OpenAiToAnthropicStreamState::default();
    let mut events = Vec::new();
    for chunk in &chunks {
        events.extend(
            openai_chunk_to_anthropic_events(&mut state, chunk)
                .unwrap()
                .events,
        );
    }

    assert!(matches!(
        events.first(),
        Some(AnthropicStreamEvent::MessageStart { .. })
    ));
    assert!(events.iter().any(|e| matches!(
        e,
        AnthropicStreamEvent::ContentBlockDelta {
            delta: router_translate::AnthropicStreamDelta::TextDelta { text },
            ..
        } if text == "Hi"
    )));
    assert!(events
        .iter()
        .any(|e| matches!(e, AnthropicStreamEvent::MessageStop)));
    let stop = events.iter().find_map(|e| match e {
        AnthropicStreamEvent::MessageDelta { delta, .. } => delta.stop_reason.clone(),
        _ => None,
    });
    assert_eq!(stop.as_deref(), Some("end_turn"));
}

#[test]
fn tool_choice_mapping() {
    use router_translate::{anthropic_to_openai_tool_choice, openai_to_anthropic_tool_choice};

    assert_eq!(
        anthropic_to_openai_tool_choice(&json!({ "type": "any" })),
        Some(json!("required"))
    );
    assert_eq!(
        openai_to_anthropic_tool_choice(&json!({
            "type": "function",
            "function": { "name": "Read" }
        })),
        Some(json!({ "type": "tool", "name": "Read" }))
    );
}

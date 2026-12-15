//! Upstream-parity hardening tests (`91ca3231ecfd` / #3290).

use router_translate::{
    anthropic_tools_to_openai, inline_schema_defs, sanitize_schema_for_gemini,
    schema_contains_definitions_or_refs, validate_json_object, AnthropicTool,
    OpenAiToolEmitOptions, SchemaInlineBudget, SchemaInlineBudgetExceeded, MAX_JSON_NESTING_DEPTH,
};
use serde_json::{json, Map, Value};
use std::time::Instant;

fn nested_json_object(depth: usize) -> Vec<u8> {
    let mut b = String::from(r#"{"a":"#);
    for _ in 1..depth {
        b.push('[');
    }
    b.push('1');
    for _ in 1..depth {
        b.push(']');
    }
    b.push('}');
    b.into_bytes()
}

fn diamond_ref_bomb_schema(levels: usize) -> Value {
    let mut defs = Map::new();
    defs.insert("d0".into(), json!({"type": "string"}));
    for i in 1..=levels {
        let prev = format!("#/$defs/d{}", i - 1);
        defs.insert(
            format!("d{i}"),
            json!({
                "type": "object",
                "properties": {
                    "a": { "$ref": prev },
                    "b": { "$ref": prev }
                }
            }),
        );
    }
    json!({
        "type": "object",
        "properties": {
            "root": { "$ref": format!("#/$defs/d{levels}") }
        },
        "$defs": defs
    })
}

#[test]
fn validate_json_object_rejects_deep_nesting_and_duplicates() {
    assert!(validate_json_object(&nested_json_object(MAX_JSON_NESTING_DEPTH)).is_ok());
    assert!(validate_json_object(&nested_json_object(MAX_JSON_NESTING_DEPTH + 1)).is_err());

    for body in [
        br#"{"model":"claude-haiku-4-5","model":"claude-opus-4-6","messages":[]}"#.as_slice(),
        br#"{"model":"claude-haiku-4-5","\u006dodel":"claude-opus-4-6","messages":[]}"#,
        br#"{"model":"m","stream":false,"stream":true}"#,
    ] {
        assert!(validate_json_object(body).is_err());
    }
}

#[test]
fn anthropic_tools_ref_bomb_returns_budget_error() {
    let bomb = diamond_ref_bomb_schema(25);
    let tools: Vec<AnthropicTool> = (0..64)
        .map(|i| AnthropicTool {
            name: format!("bomb_{i}"),
            description: Some("test".into()),
            input_schema: Some(bomb.clone()),
        })
        .collect();
    let start = Instant::now();
    let err = anthropic_tools_to_openai(&tools, OpenAiToolEmitOptions::default()).unwrap_err();
    assert_eq!(err, SchemaInlineBudgetExceeded);
    assert!(start.elapsed().as_secs_f64() < 1.0);
}

#[test]
fn gemini_budget_exhaustion_rejects_later_plain_schema() {
    let mut budget = SchemaInlineBudget::new_request();
    budget.remaining_nodes = 2;
    let schema = json!({"type": "object"});
    budget.gemini_parameters(&schema, "first").unwrap();
    assert!(budget
        .gemini_parameters(&schema, "later")
        .unwrap_err()
        .is_budget());
}

#[test]
fn large_string_ref_expansion_stops_at_byte_budget() {
    let mut props = Map::new();
    for i in 0..16 {
        props.insert(format!("p{i}"), json!({ "$ref": "#/$defs/Big" }));
    }
    let schema = json!({
        "type": "object",
        "properties": props,
        "$defs": {
            "Big": {
                "type": "string",
                "description": "a".repeat(512 << 10)
            }
        }
    });
    let got = inline_schema_defs(&schema).unwrap_err();
    assert_eq!(got, SchemaInlineBudgetExceeded);
    assert!(schema_contains_definitions_or_refs(&schema));
    assert!(sanitize_schema_for_gemini(&schema)
        .unwrap_err()
        .is_intrinsically_incompatible());
}

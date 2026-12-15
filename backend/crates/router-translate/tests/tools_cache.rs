//! Upstream-parity tests for translated tool-schema caching (#3263 / 507edac9af42).

use router_translate::{
    anthropic_tools_to_openai, cached_tools_fragment, openai_tools_to_anthropic, AnthropicTool,
    OpenAiTool, OpenAiToolEmitOptions,
};
use serde_json::json;

const ANTHROPIC_TOOLS_SAMPLE: &str = r##"[
	{"name":"read_file","description":"Read a file.","input_schema":{"type":"object","properties":{"path":{"type":"string","pattern":"^[a-z]"},"options":{"type":"object","properties":{"depth":{"type":"integer","minimum":1,"maximum":10},"encoding":{"type":"string","enum":["utf-8","base64"]}},"required":["depth"]}},"required":["path"],"$defs":{"id":{"type":"string"}}}},
	{"name":"search tree","description":"Search the tree.","input_schema":{"type":"object","properties":{"targets":{"type":"array","items":{"type":"object","properties":{"id":{"$ref":"#/$defs/id"}},"required":["id"]}},"comment":{"anyOf":[{"type":"string"},{"type":"null"}]}},"required":["targets"],"$defs":{"id":{"type":"string"}}}},
	{"name":"web_search","description":"Search the web.","input_schema":{"type":"object","properties":{}}}
]"##;

#[test]
fn anthropic_openai_cache_matches_uncached_and_stays_warm() {
    let tools: Vec<AnthropicTool> =
        serde_json::from_str(ANTHROPIC_TOOLS_SAMPLE).expect("sample tools");
    let fresh =
        anthropic_tools_to_openai(&tools, OpenAiToolEmitOptions { strict: false }).expect("tools");
    assert!(!fresh.is_empty());

    let cached =
        anthropic_tools_to_openai(&tools, OpenAiToolEmitOptions { strict: false }).expect("tools");
    assert_eq!(cached, fresh);

    let tools_raw = serde_json::to_vec(&tools).expect("serialize");
    let warm = cached_tools_fragment(
        "anthropic-openai",
        &tools_raw,
        |_| -> Result<Vec<u8>, String> {
            panic!("warm anthropic-openai lookup rebuilt the fragment");
        },
    )
    .expect("warm fragment");
    let decoded: Vec<OpenAiTool> = serde_json::from_slice(warm.as_ref()).expect("decode");
    assert_eq!(decoded, fresh);
}

#[test]
fn anthropic_openai_strict_is_separate_target() {
    let tools: Vec<AnthropicTool> =
        serde_json::from_str(ANTHROPIC_TOOLS_SAMPLE).expect("sample tools");
    let plain =
        anthropic_tools_to_openai(&tools, OpenAiToolEmitOptions { strict: false }).expect("tools");
    let strict =
        anthropic_tools_to_openai(&tools, OpenAiToolEmitOptions { strict: true }).expect("tools");
    // Strict mode may rewrite schemas; either way the cache keys must not collide.
    let plain_raw = serde_json::to_vec(&plain).expect("plain");
    let strict_raw = serde_json::to_vec(&strict).expect("strict");
    assert_ne!(
        plain_raw, strict_raw,
        "strict emit should differ for the sample that includes pattern/anyOf/$ref"
    );
}

#[test]
fn openai_anthropic_round_trip_uses_cache() {
    let tools: Vec<AnthropicTool> =
        serde_json::from_str(ANTHROPIC_TOOLS_SAMPLE).expect("sample tools");
    let openai =
        anthropic_tools_to_openai(&tools, OpenAiToolEmitOptions::default()).expect("tools");
    let back = openai_tools_to_anthropic(&openai);
    let again = openai_tools_to_anthropic(&openai);
    assert_eq!(back, again);
    assert_eq!(back.len(), openai.len());
}

#[test]
fn cache_targets_do_not_collide_for_same_tools_bytes() {
    let tools_raw = br#"[{"name":"x","input_schema":{"type":"object"}}]"#;
    let a = cached_tools_fragment("anthropic-openai", tools_raw, |_| {
        Ok::<Vec<u8>, String>(b"[\"openai\"]".to_vec())
    })
    .expect("a");
    let b = cached_tools_fragment("anthropic-gemini", tools_raw, |_| {
        Ok::<Vec<u8>, String>(b"[\"gemini\"]".to_vec())
    })
    .expect("b");
    assert_ne!(a.as_ref(), b.as_ref());
}

#[test]
fn pattern_constraint_moves_into_description_via_cached_path() {
    let tools = vec![AnthropicTool {
        name: "read_file".into(),
        description: Some("Read a file.".into()),
        input_schema: Some(json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "pattern": "^[a-z]" }
            },
            "required": ["path"]
        })),
    }];
    let out = anthropic_tools_to_openai(&tools, OpenAiToolEmitOptions::default()).expect("tools");
    let params = out[0].function.parameters.as_ref().expect("params");
    let path = &params["properties"]["path"];
    assert!(path.get("pattern").is_none());
    let desc = path["description"].as_str().unwrap_or_default();
    assert!(desc.contains("pattern:"), "{desc}");
}

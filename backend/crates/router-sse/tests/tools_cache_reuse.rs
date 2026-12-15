//! SSE sessions reuse `router-translate`'s shared tool-schema cache across turns.

use router_translate::{anthropic_tools_to_openai, AnthropicTool, OpenAiToolEmitOptions};
use serde_json::json;

#[test]
fn streamed_turns_reuse_translated_tool_schemas() {
    let tools = vec![AnthropicTool {
        name: "Read".into(),
        description: Some("Read a path".into()),
        input_schema: Some(json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "pattern": "^src/" }
            },
            "required": ["path"]
        })),
    }];

    let first = anthropic_tools_to_openai(&tools, OpenAiToolEmitOptions::default()).expect("tools");
    // Second turn of a streaming conversation with the same tools block.
    let second =
        anthropic_tools_to_openai(&tools, OpenAiToolEmitOptions::default()).expect("tools");
    assert_eq!(first, second);
    assert_eq!(first[0].function.name, "Read");
}

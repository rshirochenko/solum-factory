use crate::strictify::{close_openai_schema_objects, strictify_openai_schema};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// Anthropic tool declaration (`name` + `input_schema`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AnthropicTool {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_schema: Option<Value>,
}

/// OpenAI function tool wrapper.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OpenAiTool {
    #[serde(rename = "type")]
    pub tool_type: String,
    pub function: OpenAiFunction,
}

/// OpenAI function body.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OpenAiFunction {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
}

/// Options for tool schema emission toward OpenAI.
#[derive(Debug, Clone, Copy, Default)]
pub struct OpenAiToolEmitOptions {
    /// Attempt OpenAI strict-mode schema rewriting when possible.
    pub strict: bool,
}

/// Convert Anthropic tools → OpenAI function tools.
pub fn anthropic_tools_to_openai(
    tools: &[AnthropicTool],
    opts: OpenAiToolEmitOptions,
) -> Vec<OpenAiTool> {
    tools
        .iter()
        .map(|tool| {
            let mut parameters = tool
                .input_schema
                .clone()
                .unwrap_or_else(empty_openai_parameters);
            sanitize_openai_tool_schema(&mut parameters);
            let mut strict = None;
            if opts.strict {
                if let Some(strictified) = strictify_openai_schema(&parameters) {
                    parameters = strictified;
                    strict = Some(true);
                } else if let Some(closed) = close_openai_schema_objects(&parameters) {
                    parameters = closed;
                }
            }
            OpenAiTool {
                tool_type: "function".into(),
                function: OpenAiFunction {
                    name: tool.name.clone(),
                    description: tool.description.clone(),
                    parameters: Some(parameters),
                    strict,
                },
            }
        })
        .collect()
}

/// Convert OpenAI function tools → Anthropic tools.
pub fn openai_tools_to_anthropic(tools: &[OpenAiTool]) -> Vec<AnthropicTool> {
    tools
        .iter()
        .filter(|t| t.tool_type == "function" || t.tool_type.is_empty())
        .map(|tool| AnthropicTool {
            name: tool.function.name.clone(),
            description: tool.function.description.clone(),
            input_schema: Some(
                tool.function
                    .parameters
                    .clone()
                    .unwrap_or_else(empty_openai_parameters),
            ),
        })
        .collect()
}

fn empty_openai_parameters() -> Value {
    json!({ "type": "object", "properties": {} })
}

/// Light sanitization before OpenAI emission (strip `pattern`, ensure array items).
pub fn sanitize_openai_tool_schema(node: &mut Value) {
    let Some(obj) = node.as_object_mut() else {
        return;
    };
    if let Some(pattern) = obj.remove("pattern") {
        append_constraint_note(obj, "pattern", &pattern);
    }
    if obj.get("type").and_then(Value::as_str) == Some("array") && !obj.contains_key("items") {
        obj.insert("items".into(), json!({}));
    }
    if let Some(props) = obj.get_mut("properties").and_then(Value::as_object_mut) {
        let keys: Vec<String> = props.keys().cloned().collect();
        for key in keys {
            if let Some(child) = props.get_mut(&key) {
                sanitize_openai_tool_schema(child);
            }
        }
    }
    for key in ["items", "additionalProperties", "propertyNames", "not"] {
        if let Some(child) = obj.get_mut(key) {
            sanitize_openai_tool_schema(child);
        }
    }
    for key in ["anyOf", "oneOf", "allOf"] {
        if let Some(Value::Array(arr)) = obj.get_mut(key) {
            for branch in arr.iter_mut() {
                sanitize_openai_tool_schema(branch);
                if key == "anyOf" {
                    add_anyof_branch_type(branch);
                }
            }
        }
    }
}

fn add_anyof_branch_type(node: &mut Value) {
    let Some(obj) = node.as_object_mut() else {
        return;
    };
    if obj.contains_key("type") {
        return;
    }
    obj.insert(
        "type".into(),
        json!(["string", "number", "boolean", "object", "array", "null"]),
    );
}

fn append_constraint_note(obj: &mut Map<String, Value>, key: &str, value: &Value) {
    let note = format!("({key}: {})", compact(value));
    match obj.get("description").and_then(Value::as_str) {
        Some(desc) if !desc.is_empty() => {
            obj.insert(
                "description".into(),
                Value::String(format!("{desc} {note}")),
            );
        }
        _ => {
            obj.insert("description".into(), Value::String(note));
        }
    }
}

fn compact(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

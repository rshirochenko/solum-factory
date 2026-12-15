use crate::schema_inline::{
    inline_schema_defs_with_budget, SchemaInlineBudget, SchemaInlineBudgetExceeded,
};
use crate::strictify::{close_openai_schema_objects, strictify_openai_schema};
use crate::tools_cache::{self, targets};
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
///
/// Results are served from the shared translated-tools cache when the tools
/// JSON + target (`anthropic-openai` / `anthropic-openai-strict`) match a prior
/// build (upstream #3263). `$ref` expansion is budgeted per request (upstream
/// `91ca3231ecfd`).
pub fn anthropic_tools_to_openai(
    tools: &[AnthropicTool],
    opts: OpenAiToolEmitOptions,
) -> Result<Vec<OpenAiTool>, SchemaInlineBudgetExceeded> {
    let Ok(tools_raw) = serde_json::to_vec(tools) else {
        return anthropic_tools_to_openai_uncached(tools, opts);
    };
    let target = if opts.strict {
        targets::ANTHROPIC_OPENAI_STRICT
    } else {
        targets::ANTHROPIC_OPENAI
    };
    match tools_cache::cached_tools_fragment(target, &tools_raw, |raw| {
        let parsed: Vec<AnthropicTool> =
            serde_json::from_slice(raw).map_err(|err| format!("anthropic tools json: {err}"))?;
        let built = anthropic_tools_to_openai_uncached(&parsed, opts)
            .map_err(|_budget| "schema_inline_budget_exceeded".to_string())?;
        serde_json::to_vec(&built).map_err(|err| format!("openai tools json: {err}"))
    }) {
        Ok(fragment) => match serde_json::from_slice(fragment.as_ref()) {
            Ok(parsed) => Ok(parsed),
            Err(_) => anthropic_tools_to_openai_uncached(tools, opts),
        },
        Err(msg) if msg == "schema_inline_budget_exceeded" => Err(SchemaInlineBudgetExceeded),
        Err(_) => anthropic_tools_to_openai_uncached(tools, opts),
    }
}

fn anthropic_tools_to_openai_uncached(
    tools: &[AnthropicTool],
    opts: OpenAiToolEmitOptions,
) -> Result<Vec<OpenAiTool>, SchemaInlineBudgetExceeded> {
    let mut budget = SchemaInlineBudget::new_request();
    let mut out = Vec::with_capacity(tools.len());
    for tool in tools {
        let mut parameters = tool
            .input_schema
            .clone()
            .unwrap_or_else(empty_openai_parameters);
        let mut tool_budget = budget.for_tool();
        parameters = inline_schema_defs_with_budget(&parameters, &mut tool_budget)?;
        budget.merge_request_spend(&tool_budget);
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
        out.push(OpenAiTool {
            tool_type: "function".into(),
            function: OpenAiFunction {
                name: tool.name.clone(),
                description: tool.description.clone(),
                parameters: Some(parameters),
                strict,
            },
        });
    }
    Ok(out)
}

/// Convert OpenAI function tools → Anthropic tools.
///
/// Cached under target `openai-anthropic` (shared translated-tools LRU).
pub fn openai_tools_to_anthropic(tools: &[OpenAiTool]) -> Vec<AnthropicTool> {
    let Ok(tools_raw) = serde_json::to_vec(tools) else {
        return openai_tools_to_anthropic_uncached(tools);
    };
    match tools_cache::cached_tools_fragment(targets::OPENAI_ANTHROPIC, &tools_raw, |raw| {
        let parsed: Vec<OpenAiTool> =
            serde_json::from_slice(raw).map_err(|err| format!("openai tools json: {err}"))?;
        let built = openai_tools_to_anthropic_uncached(&parsed);
        serde_json::to_vec(&built).map_err(|err| format!("anthropic tools json: {err}"))
    }) {
        Ok(fragment) => serde_json::from_slice(fragment.as_ref())
            .unwrap_or_else(|_| openai_tools_to_anthropic_uncached(tools)),
        Err(_) => openai_tools_to_anthropic_uncached(tools),
    }
}

fn openai_tools_to_anthropic_uncached(tools: &[OpenAiTool]) -> Vec<AnthropicTool> {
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

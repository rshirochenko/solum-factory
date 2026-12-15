//! Gemini generateContent → OpenAI Chat Completions.
//!
//! Ports upstream `gemini_to_openai_chat.go` with the d634538 model-role
//! `functionResponse` preservation semantics baked in.

use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::{json, Map, Value};

use crate::error::TranslateError;
use crate::gemini::parts::{gemini_call_part, gemini_part_field, gemini_response_part};
use crate::openai::{
    OpenAiChatMessage, OpenAiChatRequest, OpenAiContentPart, OpenAiImageUrl, OpenAiMessageContent,
    OpenAiStop, OpenAiToolCall, OpenAiToolCallFunction,
};
use crate::tools::{OpenAiFunction, OpenAiTool};

/// `cachedContent` requires a native Gemini provider — cannot translate.
pub const ERR_GEMINI_CACHED_CONTENT: &str = "cachedContent requires a native Gemini provider";

/// Translate a Gemini request body (JSON) into an OpenAI chat request.
pub fn gemini_to_openai_chat(body: &Value) -> Result<OpenAiChatRequest, TranslateError> {
    if gemini_references_cached_content(body) {
        return Err(TranslateError::Unsupported(
            ERR_GEMINI_CACHED_CONTENT.into(),
        ));
    }

    let mut out = OpenAiChatRequest {
        model: body
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_string),
        messages: Vec::new(),
        ..OpenAiChatRequest::default()
    };

    if body.get("stream").and_then(Value::as_bool) == Some(true) {
        out.stream = Some(true);
    }

    if let Some(system) = gemini_system_text(body) {
        if !system.is_empty() {
            out.messages.push(OpenAiChatMessage {
                role: "system".into(),
                content: Some(OpenAiMessageContent::Text(system)),
                tool_calls: None,
                tool_call_id: None,
                name: None,
                reasoning_content: None,
            });
        }
    }

    let mut calls = GeminiCallIds::default();
    if let Some(contents) = body.get("contents").and_then(Value::as_array) {
        for content in contents {
            let role = content
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("user");
            if role == "model" {
                out.messages
                    .extend(gemini_model_turn_to_openai(content, &mut calls));
            } else {
                out.messages
                    .extend(gemini_user_turn_to_openai(content, &mut calls));
            }
        }
    }

    let calling_config = body
        .get("toolConfig")
        .or_else(|| body.get("tool_config"))
        .and_then(|tc| {
            gemini_part_field(tc, "functionCallingConfig", "function_calling_config").cloned()
        })
        .unwrap_or(Value::Null);

    let allowed = gemini_allowed_function_names(&calling_config);
    if let Some(tools) = body.get("tools") {
        let openai_tools = gemini_tools_to_openai(tools, allowed.as_ref());
        if !openai_tools.is_empty() {
            out.tools = Some(openai_tools);
            if let Some(choice) = gemini_tool_choice_to_openai(&calling_config) {
                out.tool_choice = Some(choice);
            }
        }
    }

    if let Some(config) = body
        .get("generationConfig")
        .or_else(|| body.get("generation_config"))
    {
        gemini_generation_config_to_openai(config, &mut out);
    }

    Ok(out)
}

/// Serialize [`gemini_to_openai_chat`] to JSON bytes (test/helper parity with Go).
pub fn gemini_to_openai_chat_body(body: &[u8]) -> Result<Vec<u8>, TranslateError> {
    let value: Value =
        serde_json::from_slice(body).map_err(|e| TranslateError::InvalidJson(e.to_string()))?;
    let req = gemini_to_openai_chat(&value)?;
    serde_json::to_vec(&req).map_err(|e| TranslateError::InvalidJson(e.to_string()))
}

#[derive(Default)]
struct GeminiCallIds {
    next: usize,
    by_name: HashMap<String, VecDeque<String>>,
}

impl GeminiCallIds {
    fn open(&mut self, call: &Value) -> String {
        let id = call
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                let id = format!("call_gemini_{}", self.next);
                self.next += 1;
                id
            });
        let name = call
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        self.by_name.entry(name).or_default().push_back(id.clone());
        id
    }

    fn close(&mut self, response: &Value) -> String {
        let name = response
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let pending = self.by_name.entry(name.clone()).or_default();
        if let Some(id) = response
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            if let Some(pos) = pending.iter().position(|c| c == id) {
                pending.remove(pos);
            }
            return id.to_string();
        }
        if let Some(id) = pending.pop_front() {
            return id;
        }
        let id = format!("call_gemini_{}", self.next);
        self.next += 1;
        id
    }
}

struct GeminiToolResult {
    id: String,
    content: String,
}

fn gemini_model_turn_to_openai(
    content: &Value,
    calls: &mut GeminiCallIds,
) -> Vec<OpenAiChatMessage> {
    let mut text = String::new();
    let mut tool_calls: Vec<OpenAiToolCall> = Vec::new();
    let mut results: Vec<GeminiToolResult> = Vec::new();
    let mut issued_here: HashSet<String> = HashSet::new();

    let empty = Vec::new();
    let parts = content
        .get("parts")
        .and_then(Value::as_array)
        .unwrap_or(&empty);

    for part in parts {
        if let Some(call) = gemini_call_part(part) {
            let args = match call.get("args") {
                Some(Value::Null) | None => "{}".to_string(),
                Some(v) => v.to_string(),
            };
            let id = calls.open(call);
            issued_here.insert(id.clone());
            tool_calls.push(OpenAiToolCall {
                id: id.clone(),
                call_type: "function".into(),
                function: OpenAiToolCallFunction {
                    name: call
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    arguments: args,
                },
                index: None,
            });
            continue;
        }
        if let Some(response) = gemini_response_part(part) {
            let content_raw = response
                .get("response")
                .map(|v| {
                    if v.is_null() {
                        "null".to_string()
                    } else {
                        v.to_string()
                    }
                })
                .unwrap_or_else(|| "null".to_string());
            results.push(GeminiToolResult {
                id: calls.close(response),
                content: content_raw,
            });
            continue;
        }
        if !part
            .get("thought")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            if let Some(t) = part.get("text").and_then(Value::as_str) {
                text.push_str(t);
            }
        }
    }

    let mut earlier = Vec::new();
    let mut here = Vec::new();
    for result in results {
        let message = OpenAiChatMessage {
            role: "tool".into(),
            content: Some(OpenAiMessageContent::Text(result.content)),
            tool_calls: None,
            tool_call_id: Some(result.id.clone()),
            name: None,
            reasoning_content: None,
        };
        if issued_here.contains(&result.id) {
            here.push(message);
        } else {
            earlier.push(message);
        }
    }

    let mut out = earlier;
    if !text.is_empty() || !tool_calls.is_empty() {
        out.push(OpenAiChatMessage {
            role: "assistant".into(),
            content: Some(OpenAiMessageContent::Text(text)),
            tool_calls: if tool_calls.is_empty() {
                None
            } else {
                Some(tool_calls)
            },
            tool_call_id: None,
            name: None,
            reasoning_content: None,
        });
    }
    out.extend(here);
    out
}

fn gemini_user_turn_to_openai(
    content: &Value,
    calls: &mut GeminiCallIds,
) -> Vec<OpenAiChatMessage> {
    let mut out = Vec::new();
    let mut parts: Vec<OpenAiContentPart> = Vec::new();

    let empty = Vec::new();
    let gemini_parts = content
        .get("parts")
        .and_then(Value::as_array)
        .unwrap_or(&empty);

    for part in gemini_parts {
        if let Some(response) = gemini_response_part(part) {
            let content_raw = response
                .get("response")
                .map(ToString::to_string)
                .unwrap_or_else(|| "null".to_string());
            out.push(OpenAiChatMessage {
                role: "tool".into(),
                content: Some(OpenAiMessageContent::Text(content_raw)),
                tool_calls: None,
                tool_call_id: Some(calls.close(response)),
                name: None,
                reasoning_content: None,
            });
            continue;
        }
        if let Some(url) = gemini_image_url(part) {
            if !url.is_empty() {
                parts.push(OpenAiContentPart::ImageUrl {
                    image_url: OpenAiImageUrl { url },
                });
                continue;
            }
        }
        if let Some(text) = part.get("text") {
            if let Some(s) = text.as_str() {
                parts.push(OpenAiContentPart::Text {
                    text: s.to_string(),
                });
            }
        }
    }

    if !parts.is_empty() {
        out.push(OpenAiChatMessage {
            role: "user".into(),
            content: Some(OpenAiMessageContent::Parts(parts)),
            tool_calls: None,
            tool_call_id: None,
            name: None,
            reasoning_content: None,
        });
    }
    out
}

fn gemini_references_cached_content(root: &Value) -> bool {
    for field in ["cachedContent", "cached_content"] {
        match root.get(field) {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) if s.is_empty() => {}
            Some(_) => return true,
        }
    }
    false
}

/// System instruction text from `systemInstruction` / `system_instruction`.
pub fn gemini_system_text(body: &Value) -> Option<String> {
    let instr = body
        .get("systemInstruction")
        .or_else(|| body.get("system_instruction"))?;
    if let Some(parts) = instr.get("parts").and_then(Value::as_array) {
        let mut out = String::new();
        for part in parts {
            let Some(text) = part.get("text").and_then(Value::as_str) else {
                continue;
            };
            if text.is_empty() {
                continue;
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(text);
        }
        return Some(out);
    }
    instr
        .get("text")
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn gemini_allowed_function_names(config: &Value) -> Option<HashSet<String>> {
    let names =
        gemini_part_field(config, "allowedFunctionNames", "allowed_function_names")?.as_array()?;
    if names.is_empty() {
        return None;
    }
    Some(
        names
            .iter()
            .filter_map(|n| n.as_str().map(str::to_string))
            .collect(),
    )
}

fn gemini_tools_to_openai(tools: &Value, allowed: Option<&HashSet<String>>) -> Vec<OpenAiTool> {
    let mut out = Vec::new();
    let Some(tool_arr) = tools.as_array() else {
        return out;
    };
    for tool in tool_arr {
        let Some(decls) = gemini_part_field(tool, "functionDeclarations", "function_declarations")
            .and_then(Value::as_array)
        else {
            continue;
        };
        for decl in decls {
            let name = decl
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if let Some(allowed) = allowed {
                if !allowed.contains(&name) {
                    continue;
                }
            }
            let params = gemini_part_field(decl, "parametersJsonSchema", "parameters_json_schema")
                .or_else(|| decl.get("parameters"))
                .cloned()
                .filter(Value::is_object)
                .map(lower_gemini_schema_types)
                .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
            let description = decl
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string);
            out.push(OpenAiTool {
                tool_type: "function".into(),
                function: OpenAiFunction {
                    name,
                    description,
                    parameters: Some(params),
                    strict: None,
                },
            });
        }
    }
    out
}

fn lower_gemini_schema_types(node: Value) -> Value {
    const LITERAL_KEYS: &[&str] = &["enum", "const", "default", "example", "examples"];
    const MAP_KEYS: &[&str] = &["properties", "patternProperties", "$defs", "definitions"];
    const INT64_KEYS: &[&str] = &[
        "minItems",
        "maxItems",
        "minLength",
        "maxLength",
        "minProperties",
        "maxProperties",
    ];

    match node {
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, value) in map {
                if LITERAL_KEYS.contains(&key.as_str()) {
                    out.insert(key, value);
                } else if MAP_KEYS.contains(&key.as_str()) {
                    if let Value::Object(props) = value {
                        let mut lowered = Map::new();
                        for (name, schema) in props {
                            lowered.insert(name, lower_gemini_schema_types(schema));
                        }
                        out.insert(key, Value::Object(lowered));
                    } else {
                        out.insert(key, value);
                    }
                } else if key == "type" {
                    if let Value::String(s) = value {
                        out.insert(key, Value::String(s.to_lowercase()));
                    } else {
                        out.insert(key, value);
                    }
                } else if INT64_KEYS.contains(&key.as_str()) {
                    out.insert(key, gemini_proto_int64(value));
                } else {
                    out.insert(key, lower_gemini_schema_types(value));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => {
            Value::Array(items.into_iter().map(lower_gemini_schema_types).collect())
        }
        other => other,
    }
}

fn gemini_proto_int64(value: Value) -> Value {
    match value {
        Value::String(s) => {
            if let Ok(n) = s.parse::<i64>() {
                json!(n)
            } else {
                Value::String(s)
            }
        }
        other => other,
    }
}

fn gemini_tool_choice_to_openai(config: &Value) -> Option<Value> {
    let mode = config
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_uppercase();
    match mode.as_str() {
        "ANY" => {
            let names = gemini_part_field(config, "allowedFunctionNames", "allowed_function_names")
                .and_then(Value::as_array);
            if let Some(names) = names {
                if names.len() == 1 {
                    let name = names[0].as_str().unwrap_or("");
                    return Some(json!({
                        "type": "function",
                        "function": {"name": name}
                    }));
                }
            }
            Some(json!("required"))
        }
        "VALIDATED" | "AUTO" => Some(json!("auto")),
        "NONE" => Some(json!("none")),
        _ => None,
    }
}

fn gemini_generation_config_to_openai(config: &Value, out: &mut OpenAiChatRequest) {
    if let Some(v) = config
        .get("maxOutputTokens")
        .or_else(|| config.get("max_output_tokens"))
        .and_then(Value::as_u64)
    {
        out.max_tokens = Some(v as u32);
    }
    if let Some(v) = config.get("temperature").and_then(Value::as_f64) {
        out.temperature = Some(v);
    }
    if let Some(v) = config
        .get("topP")
        .or_else(|| config.get("top_p"))
        .and_then(Value::as_f64)
    {
        out.top_p = Some(v);
    }
    if let Some(stops) = config
        .get("stopSequences")
        .or_else(|| config.get("stop_sequences"))
        .and_then(Value::as_array)
    {
        let values: Vec<String> = stops
            .iter()
            .filter_map(|s| s.as_str().map(str::to_string))
            .collect();
        if !values.is_empty() {
            out.stop = Some(OpenAiStop::Many(values));
        }
    }
}

fn gemini_image_url(part: &Value) -> Option<String> {
    if let Some(inline) = gemini_part_field(part, "inlineData", "inline_data") {
        let mime = gemini_part_field(inline, "mimeType", "mime_type")
            .and_then(Value::as_str)
            .unwrap_or("");
        let data = inline.get("data").and_then(Value::as_str).unwrap_or("");
        return Some(format!("data:{mime};base64,{data}"));
    }
    gemini_part_field(part, "fileData", "file_data").and_then(|fd| {
        gemini_part_field(fd, "fileUri", "file_uri")
            .and_then(Value::as_str)
            .map(str::to_string)
    })
}

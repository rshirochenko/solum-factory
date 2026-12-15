//! Shared Gemini part accessors (camelCase + snake_case).
//!
//! Mirrors upstream `internal/translate/gemini_parts.go` including the
//! model-role `functionResponse` helpers from weave-os/router@d634538.

use serde_json::Value;

/// Return the first present object field among `camel` / `snake`.
pub fn gemini_part_field<'a>(part: &'a Value, camel: &str, snake: &str) -> Option<&'a Value> {
    match part {
        Value::Object(map) => map
            .get(camel)
            .or_else(|| map.get(snake))
            .filter(|v| !v.is_null()),
        _ => None,
    }
}

/// `functionResponse` / `function_response` payload, if present.
pub fn gemini_response_part(part: &Value) -> Option<&Value> {
    gemini_part_field(part, "functionResponse", "function_response")
}

/// `functionCall` / `function_call` payload, if present.
pub fn gemini_call_part(part: &Value) -> Option<&Value> {
    gemini_part_field(part, "functionCall", "function_call")
}

fn parts_iter(parts: &Value) -> impl Iterator<Item = &Value> {
    parts.as_array().into_iter().flatten()
}

/// True when any part carries a tool result.
pub fn gemini_parts_have_tool_result(parts: &Value) -> bool {
    parts_iter(parts).any(|part| gemini_response_part(part).is_some())
}

/// True when any part carries a tool call.
pub fn gemini_parts_have_tool_call(parts: &Value) -> bool {
    parts_iter(parts).any(|part| gemini_call_part(part).is_some())
}

/// True when any non-thought part has spoken text.
pub fn gemini_parts_have_spoken_text(parts: &Value) -> bool {
    parts_iter(parts).any(|part| {
        if part
            .get("thought")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return false;
        }
        part.get("text")
            .and_then(Value::as_str)
            .is_some_and(|t| !t.is_empty())
    })
}

/// Concatenate non-thought text parts (newline-joined).
pub fn gemini_parts_text_without_thoughts(parts: &Value) -> String {
    let mut out = String::new();
    for part in parts_iter(parts) {
        if part
            .get("thought")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            continue;
        }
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
    out
}

/// Concatenate all text parts (including thought text; newline-joined).
pub fn gemini_parts_text(parts: &Value) -> String {
    let mut out = String::new();
    for part in parts_iter(parts) {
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
    out
}

/// Tool-result-only turn: has a functionResponse, no functionCall, no spoken text.
///
/// Thought-only text does **not** count as spoken, so Antigravity model-role
/// tool results that include hidden reasoning still classify as tool results.
pub fn gemini_tool_result_turn(parts: &Value) -> bool {
    if !gemini_parts_have_tool_result(parts) {
        return false;
    }
    !gemini_parts_have_tool_call(parts) && !gemini_parts_have_spoken_text(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn response_part_accepts_camel_and_snake() {
        let camel = json!({"functionResponse": {"name": "x"}});
        let snake = json!({"function_response": {"name": "y"}});
        assert_eq!(
            gemini_response_part(&camel).and_then(|v| v.get("name")),
            Some(&json!("x"))
        );
        assert_eq!(
            gemini_response_part(&snake).and_then(|v| v.get("name")),
            Some(&json!("y"))
        );
    }

    #[test]
    fn tool_result_turn_ignores_thought_text() {
        let parts = json!([
            {"text": "hidden", "thought": true},
            {"functionResponse": {"id": "c1", "name": "read_file", "response": {"output": "ok"}}}
        ]);
        assert!(gemini_tool_result_turn(&parts));
        assert!(!gemini_parts_have_spoken_text(&parts));
        assert!(gemini_parts_text_without_thoughts(&parts).is_empty());
    }

    #[test]
    fn mixed_spoken_text_is_not_tool_result_turn() {
        let parts = json!([
            {"text": "checking"},
            {"functionResponse": {"id": "c1", "name": "read_file", "response": {"output": "ok"}}}
        ]);
        assert!(!gemini_tool_result_turn(&parts));
        assert!(gemini_parts_have_spoken_text(&parts));
    }
}

//! Bounded JSON walks used when deriving classifier inputs from request bodies.
//!
//! Caps recursion so pathological nesting cannot hang feature extraction
//! (pairs with translate ingress nesting limits from upstream `91ca3231ecfd`).

use serde_json::Value;

/// Maximum depth when scanning request JSON for media / tool markers.
pub const MAX_CLASSIFIER_JSON_DEPTH: usize = 8;

/// Detect image-like content markers under a JSON value with a hard depth cap.
pub fn json_has_images(value: &Value) -> bool {
    scan_images(value, 0)
}

fn scan_images(value: &Value, depth: usize) -> bool {
    if depth > MAX_CLASSIFIER_JSON_DEPTH {
        return false;
    }
    match value {
        Value::Object(map) => {
            if let Some(Value::String(typ)) = map.get("type") {
                match typ.as_str() {
                    "image_url" | "input_image" | "image" => return true,
                    _ => {}
                }
            }
            map.values().any(|nested| scan_images(nested, depth + 1))
        }
        Value::Array(items) => items.iter().any(|nested| scan_images(nested, depth + 1)),
        _ => false,
    }
}

/// Count tool declarations under common OpenAI / Anthropic shapes (depth-bounded).
pub fn json_tool_count(value: &Value) -> u32 {
    let Some(tools) = value.get("tools").and_then(Value::as_array) else {
        return 0;
    };
    tools.len().min(u32::MAX as usize) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Instant;

    /// Nest `inner` under `depth` array wrappers so `inner` is visited at `depth`.
    fn nest_at_depth(inner: Value, depth: usize) -> Value {
        let mut v = inner;
        for _ in 0..depth {
            v = json!([v]);
        }
        v
    }

    fn image_marker() -> Value {
        json!({ "type": "image_url", "image_url": { "url": "https://x" } })
    }

    #[test]
    fn deep_nesting_does_not_hang() {
        // Stay modest: a 20k-deep `Value` overflows the stack on Drop; the
        // scanner itself stops at MAX_CLASSIFIER_JSON_DEPTH.
        let mut inner = json!(1);
        for _ in 0..(MAX_CLASSIFIER_JSON_DEPTH + 32) {
            inner = json!([inner]);
        }
        let body = json!({ "a": inner, "tools": [] });
        let start = Instant::now();
        assert!(!json_has_images(&body));
        assert_eq!(json_tool_count(&body), 0);
        assert!(start.elapsed().as_secs_f64() < 2.0);
    }

    #[test]
    fn detects_image_url_part() {
        let body = json!({
            "messages": [{
                "role": "user",
                "content": [{ "type": "image_url", "image_url": { "url": "https://x" } }]
            }]
        });
        assert!(json_has_images(&body));
    }

    #[test]
    fn image_at_max_depth_is_found() {
        // depth == MAX must still scan (catches `>` → `>=`).
        let body = nest_at_depth(image_marker(), MAX_CLASSIFIER_JSON_DEPTH);
        assert!(
            json_has_images(&body),
            "image at depth {MAX_CLASSIFIER_JSON_DEPTH} must be visible"
        );
    }

    #[test]
    fn image_past_max_depth_is_ignored() {
        // depth == MAX+1 must stop (catches `>` → `==` and `+` → `*` on depth).
        let body = nest_at_depth(image_marker(), MAX_CLASSIFIER_JSON_DEPTH + 1);
        assert!(
            !json_has_images(&body),
            "image at depth {} must be ignored",
            MAX_CLASSIFIER_JSON_DEPTH + 1
        );
    }

    /// Nest under object fields so `scan_images` takes the map.values() branch
    /// (`depth + 1` at that site — array nesting alone leaves that mutant alive).
    fn nest_in_objects(inner: Value, depth: usize) -> Value {
        let mut v = inner;
        for i in 0..depth {
            v = json!({ format!("k{i}"): v });
        }
        v
    }

    #[test]
    fn object_nesting_past_max_depth_is_ignored() {
        let body = nest_in_objects(image_marker(), MAX_CLASSIFIER_JSON_DEPTH + 1);
        assert!(
            !json_has_images(&body),
            "object-nested image at depth {} must be ignored",
            MAX_CLASSIFIER_JSON_DEPTH + 1
        );
    }

    #[test]
    fn object_nesting_at_max_depth_is_found() {
        let body = nest_in_objects(image_marker(), MAX_CLASSIFIER_JSON_DEPTH);
        assert!(
            json_has_images(&body),
            "object-nested image at depth {MAX_CLASSIFIER_JSON_DEPTH} must be visible"
        );
    }

    #[test]
    fn json_tool_count_reads_tools_array_length() {
        assert_eq!(json_tool_count(&json!({})), 0);
        assert_eq!(json_tool_count(&json!({ "tools": "nope" })), 0);
        assert_eq!(json_tool_count(&json!({ "tools": [] })), 0);
        assert_eq!(
            json_tool_count(&json!({ "tools": [{ "name": "a" }, { "name": "b" }] })),
            2
        );
        assert_eq!(
            json_tool_count(&json!({ "tools": [{}, {}, {}] })),
            3
        );
    }
}

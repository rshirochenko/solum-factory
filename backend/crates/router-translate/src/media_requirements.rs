//! Bounded media-requirement scans for OpenAI-shaped JSON bodies.
//!
//! Mirrors weave-os/router `openAIMediaRequirements` depth bound (`91ca3231ecfd`).

use serde_json::Value;

/// Maximum recursion depth when scanning OpenAI content for media markers.
pub const MAX_OPENAI_MEDIA_DEPTH: usize = 8;

/// Detect `input_audio` / `input_file` markers under an OpenAI request body.
pub fn openai_media_requirements(body: &Value) -> (bool, bool) {
    let mut audio = false;
    let mut files = false;
    visit_openai_media(body, 0, &mut audio, &mut files);
    (audio, files)
}

fn visit_openai_media(value: &Value, depth: usize, audio: &mut bool, files: &mut bool) {
    if depth > MAX_OPENAI_MEDIA_DEPTH {
        return;
    }
    match value {
        Value::Object(map) => {
            if let Some(Value::String(typ)) = map.get("type") {
                match typ.as_str() {
                    "input_audio" => *audio = true,
                    "input_file" => *files = true,
                    _ => {}
                }
            }
            if *audio && *files {
                return;
            }
            for nested in map.values() {
                visit_openai_media(nested, depth + 1, audio, files);
                if *audio && *files {
                    return;
                }
            }
        }
        Value::Array(items) => {
            for nested in items {
                visit_openai_media(nested, depth + 1, audio, files);
                if *audio && *files {
                    return;
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Instant;

    fn nested_json_object(depth: usize) -> Value {
        let mut inner = json!(1);
        for _ in 1..depth {
            inner = json!([inner]);
        }
        json!({ "a": inner })
    }

    #[test]
    fn deep_body_bounded() {
        // Depth is capped at MAX_OPENAI_MEDIA_DEPTH; build past that without a
        // 20k-deep `Value` tree (serde_json Drop would overflow the stack).
        let deep = nested_json_object(MAX_OPENAI_MEDIA_DEPTH + 32);
        let start = Instant::now();
        let (audio, files) = openai_media_requirements(&deep);
        assert!(!audio);
        assert!(!files);
        assert!(start.elapsed().as_secs_f64() < 2.0);
    }

    #[test]
    fn detects_normal_media() {
        let normal = json!({
            "messages": [{
                "role": "user",
                "content": [
                    { "type": "input_audio", "data": "x" },
                    { "type": "input_file", "file_id": "f" }
                ]
            }]
        });
        let (audio, files) = openai_media_requirements(&normal);
        assert!(audio);
        assert!(files);
    }
}

//! Claude Code route structural body (upstream `claude_route.go`).
//!
//! Large tool-result payloads are replaced with empty JSON strings so routing
//! can scan a compact clone. Nested `"text"` parts and `"image"` `source.data`
//! are both visited (upstream #3378).

use crate::json_span::{top_level_field, JsonSpan, SpanKind};

/// Bodies smaller than this skip compaction (upstream `minRouteScanBytes`).
pub const MIN_ROUTE_SCAN_BYTES: usize = 256 << 10;
/// Tool payload JSON strings shorter than this stay intact (`minToolPayloadBytes`).
pub const MIN_TOOL_PAYLOAD_BYTES: usize = 8 << 10;

/// Compact oversized Claude Code tool payloads for routing.
///
/// Returns a clone of `body` when the request is ineligible or nothing was
/// compacted. The original request bytes are never mutated.
pub fn claude_code_route_structural_body(body: &[u8]) -> Vec<u8> {
    if body.len() < MIN_ROUTE_SCAN_BYTES {
        return body.to_vec();
    }
    let Some(messages) = top_level_field(body, "messages") else {
        return body.to_vec();
    };
    if !messages.is_array() {
        return body.to_vec();
    }

    let mut replacements: Vec<(usize, usize)> = Vec::new();
    messages.each_array_elem(|message| {
        if message.raw.len() < MIN_TOOL_PAYLOAD_BYTES {
            return true;
        }
        let role = message
            .first_object_field("role")
            .and_then(JsonSpan::string_value);
        if role.as_deref() != Some("user") {
            return true;
        }
        if let Some(content) = message.first_object_field("content") {
            visit_tool_payloads(content, |value, _image| {
                if value.kind() != SpanKind::String || value.raw.len() < MIN_TOOL_PAYLOAD_BYTES {
                    return;
                }
                replacements.push((value.index, value.raw.len()));
            });
        }
        true
    });

    if replacements.is_empty() {
        return body.to_vec();
    }

    let mut out = Vec::with_capacity(body.len());
    let mut start = 0;
    for (index, raw_len) in replacements {
        if index < start || index + raw_len > body.len() {
            return body.to_vec();
        }
        out.extend_from_slice(&body[start..index]);
        out.extend_from_slice(br#""""#);
        start = index + raw_len;
    }
    out.extend_from_slice(&body[start..]);
    out
}

fn visit_tool_payloads(content: JsonSpan<'_>, mut visit: impl FnMut(JsonSpan<'_>, bool)) {
    if !content.is_array() {
        return;
    }
    content.each_array_elem(|block| {
        let ty = block
            .first_object_field("type")
            .and_then(JsonSpan::string_value);
        if ty.as_deref() != Some("tool_result") {
            return true;
        }
        let Some(result) = block.first_object_field("content") else {
            return true;
        };
        if !result.is_array() {
            visit(result, false);
            return true;
        }
        result.each_array_elem(|part| {
            match part
                .first_object_field("type")
                .and_then(JsonSpan::string_value)
                .as_deref()
            {
                Some("text") => {
                    if let Some(text) = part.first_object_field("text") {
                        visit(text, false);
                    }
                }
                Some("image") => {
                    if let Some(data) = part
                        .first_object_field("source")
                        .and_then(|source| source.first_object_field("data"))
                    {
                        visit(data, true);
                    }
                }
                _ => {}
            }
            true
        });
        true
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compact_parity(body: &[u8]) -> Vec<u8> {
        let structural = claude_code_route_structural_body(body);
        assert!(
            serde_json::from_slice::<serde_json::Value>(&structural).is_ok(),
            "structural body must stay valid JSON"
        );
        structural
    }

    #[test]
    fn claude_code_route_preserves_tool_history_compacts_large_payloads() {
        let text = "café\\t\\\"quoted\\\"\\n".repeat(10_000);
        let image = "QUJD".repeat(40_000);
        let body = format!(
            r#"{{
		"model":"weave-auto","messages":[
			{{"role":"user","content":"Review the failures"}},
			{{"role":"assistant","content":[
				{{"type":"thinking","thinking":"check","signature":"abc"}},
				{{"type":"tool_use","name":"Read","id":"a","input":{{}}}},
				{{"type":"tool_use","name":"Read","id":"b","input":{{}}}}
			]}},
			{{"role":"user","content":[
				{{"type":"tool_result","tool_use_id":"a","content":"FAILED\n{text}"}},
				{{"type":"tool_result","tool_use_id":"b","content":[
					{{"type":"text","text":"caption"}},
					{{"type":"image","source":{{"type":"base64","data":"{image}"}}}},
					{{"type":"image","source":{{"type":"base64","data":"YQ=="}}}}
				],"cache_control":{{"type":"ephemeral","ttl":"1h"}}}},
				{{"type":"text","text":"What happened?"}}
			]}}
		],"metadata":{{"user_id":"session"}},"tools":[{{"name":"Read"}}],"max_tokens":1024
	}}"#
        );
        let structural = compact_parity(body.as_bytes());
        assert!(structural.len() < 2048, "len={}", structural.len());
        let parsed: serde_json::Value = serde_json::from_slice(&structural).unwrap();
        assert_eq!(
            parsed["messages"][2]["content"][0]["content"],
            serde_json::json!("")
        );
        assert_eq!(
            parsed["messages"][2]["content"][1]["content"][1]["source"]["data"],
            serde_json::json!("")
        );
        assert_eq!(
            parsed["messages"][2]["content"][1]["content"][2]["source"]["data"],
            serde_json::json!("YQ==")
        );
    }

    #[test]
    fn claude_code_route_skips_small_or_ineligible_bodies() {
        let small_tool = format!(
            r#"{{"messages":[{{"role":"user","content":[{{"type":"tool_result","content":"{}"}}]}}]}}"#,
            "x".repeat(16_000)
        );
        let large_text = format!(
            r#"{{"messages":[{{"role":"user","content":[{{"type":"text","text":"{}"}}]}}]}}"#,
            "x".repeat(300_000)
        );
        for body in [small_tool, large_text] {
            let got = claude_code_route_structural_body(body.as_bytes());
            assert_eq!(got, body.as_bytes());
        }
    }

    #[test]
    fn claude_code_route_compacts_tool_text_parts() {
        let template = r#"{"model":"weave-auto","messages":[
		{"role":"user","content":"Review the output"},
		{"role":"assistant","content":[{"type":"tool_use","id":"a","name":"Read","input":{}}]},
		{"role":"user","content":[{"type":"tool_result","tool_use_id":"a","is_error":true,"content":[
			{"type":"text","text":"%s"},
			{"type":"text","text":"%s"},
			{"type":"text","text":"%s"}%s
		],"cache_control":{"type":"ephemeral","ttl":"1h"}},{"type":"text","text":"Why?"}]}
	]}"#;
        let image_tmpl =
            r#",{"type":"image","source":{"type":"base64","media_type":"image/png","data":"%s"}}"#;
        let payload = format!("FAILED {}", r#"café\n\"quoted\"\t"#.repeat(18_000));
        let below = "x".repeat(MIN_TOOL_PAYLOAD_BYTES - 3);
        let at = "y".repeat(MIN_TOOL_PAYLOAD_BYTES - 2);

        let cases = [
            ("text", String::new(), String::new()),
            (
                "mixed",
                image_tmpl.replace("%s", &"QUJD".repeat(4096)),
                image_tmpl.replace("%s", ""),
            ),
        ];
        for (name, extra, compact) in cases {
            let body = template
                .replacen("%s", &payload, 1)
                .replacen("%s", &below, 1)
                .replacen("%s", &at, 1)
                .replacen("%s", &extra, 1);
            let got = compact_parity(body.as_bytes());
            let want = template
                .replacen("%s", "", 1)
                .replacen("%s", &below, 1)
                .replacen("%s", "", 1)
                .replacen("%s", &compact, 1);
            assert_eq!(String::from_utf8(got).unwrap(), want, "{name}");
        }
    }
}

//! Parity tests for Responses input single-pass byte splicing
//! (upstream `responses_badge_strip_test.go` + selected `responses_test.go` cases).

use router_translate::{
    strip_feedback_footer_from_responses_input, strip_routing_badge_from_responses_input,
    RESCUE_DETAIL_PREFIX, ROUTER_NOTICE_SENTINEL,
};
use serde_json::Value;

fn text_at(body: &[u8], pointer: &str) -> String {
    let v: Value = serde_json::from_slice(body).expect("json");
    v.pointer(pointer)
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string()
}

fn input_len(body: &[u8]) -> usize {
    let v: Value = serde_json::from_slice(body).expect("json");
    v.get("input")
        .and_then(|i| i.as_array())
        .map(|a| a.len())
        .unwrap_or(0)
}

#[test]
fn strip_feedback_footer_escaped_unicode_marker() {
    let body = br#"{"input":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"answer\n\n\u005fWeave Router feedback:_ good"}]}]}"#;
    let out = strip_feedback_footer_from_responses_input(body).expect("strip");
    assert!(serde_json::from_slice::<Value>(&out).is_ok());
    assert_eq!(text_at(&out, "/input/0/content/0/text"), "answer");
}

#[test]
fn strip_feedback_footer_string_content_and_mixed_items() {
    const FOOTER_JSON: &str = r#"\n\n_Weave Router feedback:_ good"#;
    let body = format!(
        r#"{{"model":"gpt-5.6-sol","input":[{{"type":"message","role":"user","content":"u{footer}"}},{{"type":"function_call","call_id":"call_1","name":"run","arguments":"{{}}"}},{{"type":"message","role":"assistant","content":"a <tag> & \"q\"{footer}"}},{{"type":"message","role":"assistant","content":"clean"}},{{"type":"message","role":"assistant","content":[{{"type":"output_text","text":"p1{footer}"}},{{"type":"output_text","text":"p2"}}]}}]}}"#,
        footer = FOOTER_JSON
    );
    let body = body.into_bytes();
    let orig = body.clone();

    let out = strip_feedback_footer_from_responses_input(&body).expect("strip");
    assert_eq!(body, orig, "caller body must not be mutated");
    assert!(serde_json::from_slice::<Value>(&out).is_ok());
    assert_eq!(
        text_at(&out, "/input/0/content"),
        "u\n\n_Weave Router feedback:_ good"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&out).unwrap()["input"][1]["call_id"],
        "call_1"
    );
    assert_eq!(text_at(&out, "/input/2/content"), r#"a <tag> & "q""#);
    assert_eq!(text_at(&out, "/input/3/content"), "clean");
    assert_eq!(text_at(&out, "/input/4/content/0/text"), "p1");
    assert_eq!(text_at(&out, "/input/4/content/1/text"), "p2");
    assert!(
        !std::str::from_utf8(&out).unwrap().contains(r"\u003c"),
        "must not HTML-escape <"
    );
}

#[test]
fn strip_routing_badge_rescue_detail_and_missing_text_field() {
    let badge_with_rescue = format!(
        "{ROUTER_NOTICE_SENTINEL}**Weave Router** — model-a ← model-b\\n\\n{RESCUE_DETAIL_PREFIX}fallback ok\\n\\n"
    );
    let stacked_badges = format!(
        "{ROUTER_NOTICE_SENTINEL}**Weave Router** — m1\\n\\n{ROUTER_NOTICE_SENTINEL}**Weave Router** — m2\\n\\n"
    );
    let body = format!(
        r#"{{"input":[{{"type":"message","role":"assistant","content":[{{"type":"output_text"}}]}},{{"type":"message","role":"assistant","content":[{{"type":"output_text","text":"{badge_with_rescue}kept <tag>"}}]}},{{"type":"message","role":"assistant","content":"{stacked_badges}stacked"}},{{"type":"message","role":"assistant","content":[{{"type":"output_text"}},{{"type":"output_text","text":"second"}}]}}]}}"#
    );
    let body = body.into_bytes();
    let orig = body.clone();

    let out = strip_routing_badge_from_responses_input(&body).expect("strip");
    assert_eq!(body, orig, "caller body must not be mutated");
    assert!(serde_json::from_slice::<Value>(&out).is_ok());
    assert_eq!(input_len(&out), 3);
    assert_eq!(text_at(&out, "/input/0/content/0/text"), "kept <tag>");
    assert_eq!(text_at(&out, "/input/1/content"), "stacked");
    assert_eq!(text_at(&out, "/input/2/content/1/text"), "second");
    assert!(!std::str::from_utf8(&out).unwrap().contains(r"\u003c"));
}

#[test]
fn strip_feedback_footer_clean_preserves_exact_bytes() {
    let body = b"{ \"input\" : [ {\"type\":\"message\",\"role\":\"assistant\",\"content\":\"plain\"} ] }\n";
    let out = strip_feedback_footer_from_responses_input(body).expect("strip");
    assert_eq!(body.as_slice(), out.as_slice());
}

#[test]
fn strip_routing_badge_preserves_native_fields() {
    let body = r#"{
		"model":"gpt-5.6-sol",
		"input":[
			{"type":"message","role":"user","content":[{"type":"input_text","text":"**WEAVE ROUTER** — quoted\n\ndo not strip"}]},
			{"type":"reasoning","id":"rs_1","encrypted_content":"opaque"},
			{"type":"message","id":"msg_1","role":"assistant","status":"completed","content":[
				{"type":"refusal","refusal":""},
				{"type":"output_text","text":"\u2063\u2060\u2063\u2060**Weave Router** — gpt-5.6-terra ← gpt-5.6-sol\n\nanswer","annotations":[{"type":"url_citation","url":"https://example.com"}]},
				{"type":"output_text","text":"**WEAVE ROUTER** — user-authored\n\nlater part"}
			]},
			{"type":"function_call","id":"fc_1","call_id":"call_1","name":"lookup","arguments":"{\"x\":1}"}
		],
		"metadata":{"keep":true}
	}"#;

    let out = strip_routing_badge_from_responses_input(body.as_bytes()).expect("strip");
    assert_eq!(
        text_at(&out, "/input/0/content/0/text"),
        "**WEAVE ROUTER** — quoted\n\ndo not strip"
    );
    assert_eq!(text_at(&out, "/input/1/encrypted_content"), "opaque");
    assert_eq!(text_at(&out, "/input/2/content/1/text"), "answer");
    assert_eq!(
        text_at(&out, "/input/2/content/1/annotations/0/url"),
        "https://example.com"
    );
    assert_eq!(
        text_at(&out, "/input/2/content/2/text"),
        "**WEAVE ROUTER** — user-authored\n\nlater part"
    );
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["input"][3]["call_id"], "call_1");
    assert_eq!(v["metadata"]["keep"], true);
}

#[test]
fn strip_routing_badge_removes_selection_reasoning() {
    let body = r#"{"input":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"\u2063\u2060\u2063\u2060✦ **Weave Router** → claude-sonnet-5\nREASONING: This part of the conversation was classified as high difficulty.\n\nanswer"}]}]}"#;
    let cleaned = strip_routing_badge_from_responses_input(body.as_bytes()).expect("strip");
    assert_eq!(text_at(&cleaned, "/input/0/content/0/text"), "answer");
}

#[test]
fn strip_routing_badge_drops_badge_only_assistant_item() {
    let badge = r#"\u2063\u2060\u2063\u2060**Weave Router** — gpt-5.6-terra ← gpt-5.6-sol\n\n"#;
    let body = format!(
        r#"{{
		"model":"gpt-5.6-sol",
		"input":[
			{{"type":"message","role":"user","content":"go"}},
			{{"type":"message","role":"assistant","content":"{badge}"}},
			{{"type":"message","role":"assistant","content":[{{"type":"output_text","text":"{badge}"}}]}},
			{{"type":"function_call","call_id":"call_1","name":"shell","arguments":"{{}}" }}
		]
	}}"#
    );
    let out = strip_routing_badge_from_responses_input(body.as_bytes()).expect("strip");
    assert_eq!(input_len(&out), 2);
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["input"][0]["role"], "user");
    assert_eq!(v["input"][1]["call_id"], "call_1");
}

#[test]
fn strip_routing_badge_drops_already_empty_assistant_shell() {
    let body = br#"{"input":[
		{"type":"message","role":"assistant","content":[{"type":"output_text","text":""}]},
		{"type":"function_call","call_id":"call_1","name":"shell","arguments":"{}"}
	]}"#;
    let out = strip_routing_badge_from_responses_input(body).expect("strip");
    assert_eq!(input_len(&out), 1);
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["input"][0]["type"], "function_call");
}

#[test]
fn strip_routing_badge_keeps_item_with_remaining_content() {
    let body = r#"{
		"model":"gpt-5.6-sol",
		"input":[
			{"type":"message","role":"assistant","content":[
				{"type":"output_text","text":"\u2063\u2060\u2063\u2060**Weave Router** — gpt-5.6-terra\n\n"},
				{"type":"output_text","text":"the answer"}
			]}
		]
	}"#;
    let out = strip_routing_badge_from_responses_input(body.as_bytes()).expect("strip");
    assert_eq!(input_len(&out), 1);
    assert_eq!(text_at(&out, "/input/0/content/0/text"), "");
    assert_eq!(text_at(&out, "/input/0/content/1/text"), "the answer");
}

#[test]
fn strip_routing_badge_strips_only_first_text_part() {
    let badge =
        format!("{ROUTER_NOTICE_SENTINEL}**Weave Router** — gpt-5.6-terra ← gpt-5.6-sol\n\n");
    let badge_json =
        format!("{ROUTER_NOTICE_SENTINEL}**Weave Router** — gpt-5.6-terra ← gpt-5.6-sol\\n\\n");
    let body = format!(
        r#"{{"input":[
{{"role":"assistant","content":[
{{"type":"input_text","text":"{badge_json}answer"}},
{{"type":"output_text","text":"{badge_json}later text"}},
{{"type":"image","source":{{"url":"https://example.com/image"}}}}
],"extension":{{"keep":true}}}},
{{"type":"message","role":"user","content":[{{"type":"input_text","text":"{badge_json}quoted"}}]}}
]}}"#
    );
    let out = strip_routing_badge_from_responses_input(body.as_bytes()).expect("strip");
    assert_eq!(text_at(&out, "/input/0/content/0/text"), "answer");
    assert_eq!(
        text_at(&out, "/input/0/content/1/text"),
        format!("{badge}later text")
    );
    assert_eq!(
        text_at(&out, "/input/0/content/2/source/url"),
        "https://example.com/image"
    );
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["input"][0]["extension"]["keep"], true);
    assert_eq!(
        text_at(&out, "/input/1/content/0/text"),
        format!("{badge}quoted")
    );
}

#[test]
fn strip_routing_badge_no_match_preserves_bytes() {
    let body = b"{ \"model\" : \"gpt-5.6-sol\", \"input\" : [{\"type\":\"message\",\"role\":\"assistant\",\"content\":\"plain answer\"}] }\n";
    let out = strip_routing_badge_from_responses_input(body).expect("strip");
    assert_eq!(body.as_slice(), out.as_slice());
}

#[test]
fn strip_routing_badge_preserves_organic_assistant_heading() {
    let body = "{ \"model\" : \"gpt-5.6-sol\", \"input\" : [{\"type\":\"message\",\"role\":\"assistant\",\"content\":\"**WEAVE ROUTER** — an ordinary heading\\n\\nkeep this paragraph\"}] }\n";
    let out = strip_routing_badge_from_responses_input(body.as_bytes()).expect("strip");
    assert_eq!(body.as_bytes(), out.as_slice());
}

#[test]
fn strip_feedback_footer_basic() {
    let body = r#"{"input":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"answer\n\n_Weave Router feedback:_ `$rf +` good experience · `$rf -` poor experience"}]}]}"#;
    let out = strip_feedback_footer_from_responses_input(body.as_bytes()).expect("strip");
    assert_eq!(text_at(&out, "/input/0/content/0/text"), "answer");
}

#[test]
fn strip_feedback_footer_strips_all_matching_text_parts() {
    const FOOTER: &str =
        "\n\n_Weave Router feedback:_ `$rf +` good experience · `$rf -` poor experience";
    const FOOTER_JSON: &str =
        r#"\n\n_Weave Router feedback:_ `$rf +` good experience · `$rf -` poor experience"#;
    let body = format!(
        r#"{{"input":[
{{"type":"message","role":"assistant","content":[
{{"type":"output_text","text":"first{FOOTER_JSON}","annotations":[{{"type":"url_citation","url":"https://example.com"}}]}},
{{"type":"input_text","text":"second{FOOTER_JSON}"}},
{{"type":"image","detail":"high"}}
]}},
{{"type":"message","role":"user","content":[{{"type":"output_text","text":"user{FOOTER_JSON}"}}]}}
]}}"#
    );
    let out = strip_feedback_footer_from_responses_input(body.as_bytes()).expect("strip");
    assert_eq!(text_at(&out, "/input/0/content/0/text"), "first");
    assert_eq!(text_at(&out, "/input/0/content/1/text"), "second");
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["input"][0]["content"][2]["detail"], "high");
    assert_eq!(
        text_at(&out, "/input/1/content/0/text"),
        format!("user{FOOTER}")
    );
}

#[test]
fn strip_routing_badge_non_text_part_keeps_badge_only_item() {
    let badge = format!("{ROUTER_NOTICE_SENTINEL}**Weave Router** — m\\n\\n");
    let body = format!(
        r#"{{"input":[{{"type":"message","role":"assistant","content":[{{"type":"output_text","text":"{badge}"}},{{"type":"refusal","refusal":"no"}}]}}]}}"#
    );
    let out = strip_routing_badge_from_responses_input(body.as_bytes()).expect("strip");
    assert_eq!(input_len(&out), 1);
    assert_eq!(text_at(&out, "/input/0/content/0/text"), "");
    assert_eq!(text_at(&out, "/input/0/content/1/refusal"), "no");
}

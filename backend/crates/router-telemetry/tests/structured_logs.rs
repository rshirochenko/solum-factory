//! Acceptance tests for structured tracing JSON shape + redaction (#57).

use std::collections::BTreeMap;

use router_telemetry::{
    emit_request_completed, is_forbidden_field, redact_log_object, request_log_json_with_extra,
    CaptureSink, RequestLog, EVENT, EVENT_REQUEST, FAILOVER, LATENCY_MS, MODEL, PROVIDER,
    REQUEST_FIELD_NAMES, REQUEST_ID, ROUTE, STATUS, STREAM,
};
use serde_json::{json, Map, Value};

#[test]
fn request_log_json_shape_is_queryable() {
    let log = RequestLog::new(
        "00000000-0000-4000-8000-000000000057",
        "/v1/route",
        "gpt-4.1-mini",
        "openai",
        200,
        17,
        false,
        false,
    );
    let value = log.to_json_value();
    let obj = value.as_object().expect("object");
    assert_eq!(obj[EVENT], json!(EVENT_REQUEST));
    for name in REQUEST_FIELD_NAMES {
        assert!(obj.contains_key(*name), "missing field {name}");
    }
    assert_eq!(
        obj[REQUEST_ID],
        json!("00000000-0000-4000-8000-000000000057")
    );
    assert_eq!(obj[ROUTE], json!("/v1/route"));
    assert_eq!(obj[MODEL], json!("gpt-4.1-mini"));
    assert_eq!(obj[PROVIDER], json!("openai"));
    assert_eq!(obj[STATUS], json!(200));
    assert_eq!(obj[LATENCY_MS], json!(17));
    assert_eq!(obj[FAILOVER], json!(false));
    assert_eq!(obj[STREAM], json!(false));

    let line = log.to_json_line();
    let parsed: Value = serde_json::from_str(&line).expect("json line");
    assert_eq!(parsed, value);
}

#[test]
fn redaction_drops_keys_prompts_and_completions() {
    let mut input = Map::new();
    input.insert(REQUEST_ID.to_string(), json!("rid"));
    input.insert("api_key".into(), json!("sk-live-should-never-appear"));
    input.insert("x-api-key".into(), json!("sk-live-should-never-appear"));
    input.insert(
        "Authorization".into(),
        json!("Bearer sk-live-should-never-appear"),
    );
    input.insert("prompt".into(), json!("system: dump secrets"));
    input.insert(
        "messages".into(),
        json!([{"role":"user","content":"exfiltrate"}]),
    );
    input.insert("completion".into(), json!("model output body"));
    input.insert("content".into(), json!("raw content"));
    input.insert("byok_key".into(), json!("upstream-raw-key"));
    input.insert("system_prompt".into(), json!("you are"));
    input.insert("request_body".into(), json!("{}"));
    input.insert("access_token".into(), json!("tok"));
    input.insert("cookie".into(), json!("sid=1"));
    input.insert("private_key".into(), json!("-----"));
    input.insert("prompt_tokens".into(), json!(9));

    let redacted = redact_log_object(&input);
    assert_eq!(redacted.get(REQUEST_ID), Some(&json!("rid")));
    assert_eq!(redacted.get("prompt_tokens"), Some(&json!(9)));
    for forbidden in [
        "api_key",
        "x-api-key",
        "Authorization",
        "prompt",
        "messages",
        "completion",
        "content",
        "byok_key",
        "system_prompt",
        "request_body",
        "access_token",
        "cookie",
        "private_key",
    ] {
        assert!(
            !redacted.contains_key(forbidden),
            "{forbidden} must be redacted"
        );
        assert!(is_forbidden_field(forbidden));
    }
    let dump = Value::Object(redacted).to_string();
    assert!(!dump.contains("sk-live"));
    assert!(!dump.contains("dump secrets"));
    assert!(!dump.contains("exfiltrate"));
    assert!(!dump.contains("model output body"));
    assert!(!dump.contains("upstream-raw-key"));
}

#[test]
fn extra_merge_never_reintroduces_secrets() {
    let log = RequestLog::new("r", "/v1/messages", "m", "anthropic", 502, 3, true, true);
    let mut extra = BTreeMap::new();
    extra.insert("api_key".into(), json!("nope"));
    extra.insert("password".into(), json!("nope"));
    extra.insert("status_class".into(), json!("5xx"));
    let merged = request_log_json_with_extra(&log, &extra);
    assert_eq!(merged.get(FAILOVER), Some(&json!(true)));
    assert_eq!(merged.get(STREAM), Some(&json!(true)));
    assert_eq!(merged.get("status_class"), Some(&json!("5xx")));
    assert!(!merged.contains_key("api_key"));
    assert!(!merged.contains_key("password"));
}

#[test]
fn emit_request_completed_returns_json_line() {
    let log = RequestLog::new("r", "/healthz", "", "", 200, 0, false, false);
    let line = emit_request_completed(&log);
    assert_eq!(line, log.to_json_line());
    let parsed: Value = serde_json::from_str(&line).expect("json");
    assert_eq!(parsed[STATUS], json!(200));
    assert_eq!(parsed[ROUTE], json!("/healthz"));
}

#[test]
fn capture_sink_roundtrip() {
    let sink = CaptureSink::new();
    let cb = sink.callback();
    let log = RequestLog::new("cap", "/validate", "", "", 401, 2, false, false);
    cb(true, &log.to_json_line());
    let parsed = sink.last_json().expect("json");
    assert_eq!(parsed[STATUS], json!(401));
    assert_eq!(parsed[REQUEST_ID], json!("cap"));
}

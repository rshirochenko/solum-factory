//! Differential tests vs recorded weave-os/router golden fixtures (no Node).

use std::fs;
use std::path::PathBuf;

use router_serving::{FailoverClass, FailoverPolicy};
use router_sse::{encode_done, SseParser};
use serde_json::Value;

fn fixture(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../factory/fixtures/differential")
        .join(name);
    let raw = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_str(&raw).expect("fixture json")
}

#[test]
fn differential_failover_status_class_matches_upstream_oracle() {
    let doc = fixture("failover_status_class.json");
    let policy = FailoverPolicy::default();
    for case in doc["cases"].as_array().expect("cases array") {
        let status = case["status"].as_u64().expect("status") as u16;
        let expected = case["class"].as_str().expect("class");
        let got = match policy.classify_status(status) {
            FailoverClass::Retryable => "retryable",
            FailoverClass::NonRetryable => "non_retryable",
        };
        assert_eq!(got, expected, "status {status}");
    }
}

#[test]
fn differential_route_response_required_fields_present_on_example() {
    let doc = fixture("route_response_required_fields.json");
    let example = &doc["example_stub_decision"];
    for field in doc["required_fields"].as_array().expect("required_fields") {
        let name = field.as_str().expect("field name");
        assert!(
            example.get(name).is_some(),
            "example missing required field {name}"
        );
    }
    assert_eq!(example["model"], "claude-haiku-4-5");
    assert_eq!(example["provider"], "anthropic");
}

#[test]
fn differential_validate_response_shape_example() {
    let doc = fixture("validate_response_shape.json");
    let example = &doc["example"];
    assert_eq!(example["valid"], true);
    assert_eq!(example["shared"], true);
    assert!(example["installation"]["id"].as_str().is_some());
    assert!(example["installation"]["name"].as_str().is_some());
}

#[test]
fn differential_sse_done_sentinel_matches_upstream() {
    let doc = fixture("sse_done_sentinel.json");
    let encoded = encode_done();
    let text = String::from_utf8(encoded.to_vec()).expect("utf8");
    let needle = doc["encoded_contains"].as_str().expect("needle");
    assert!(
        text.contains(needle),
        "encode_done missing {needle:?}: {text:?}"
    );

    let mut parser = SseParser::new();
    let frames = parser.push(encoded.as_ref()).expect("parse done");
    assert!(
        frames.iter().any(|f| f.is_done()),
        "done sentinel must parse as done"
    );
}

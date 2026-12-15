//! OpenAPI contract tests for `/v1` — validate requests and responses both ways.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use jsonschema::Validator;
use router_api::{build_app, AppState, RouteServices};
use router_auth::{authenticate_routing_token, Aes256GcmEncryptor, Encryptor, MemoryAuthStore};
use router_providers::{AnthropicClient, OpenAiClient, ProviderRegistry};
use router_telemetry::{InMemoryTelemetrySink, TelemetrySink};
use router_ui::AdminUiState;
use serde_json::{json, Map, Value};
use tower::ServiceExt;
use uuid::Uuid;
use wiremock::MockServer;

fn openapi_doc() -> Value {
    // Prefer JSON companion to avoid deprecated serde_yaml / unsafe-libyaml (RUSTSEC-2024-0449).
    // Human-edited source remains `backend/openapi/v1.yaml`; keep JSON in sync.
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../backend/openapi/v1.json");
    let raw = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_str(&raw).expect("parse openapi json")
}

fn component_schema(doc: &Value, name: &str) -> Value {
    doc.pointer(&format!("/components/schemas/{name}"))
        .cloned()
        .unwrap_or_else(|| panic!("missing components.schemas.{name}"))
}

/// Build a Draft JSON Schema that inlines `#/components/schemas/*` via `$defs`.
fn validator_for_component(doc: &Value, name: &str) -> Validator {
    let schemas = doc
        .pointer("/components/schemas")
        .and_then(|v| v.as_object())
        .expect("components.schemas");

    let mut defs = Map::new();
    for (key, schema) in schemas {
        defs.insert(key.clone(), rewrite_component_refs(schema));
    }

    let mut root = rewrite_component_refs(&component_schema(doc, name));
    if let Value::Object(map) = &mut root {
        map.insert("$defs".into(), Value::Object(defs));
    } else {
        root = json!({
            "allOf": [root],
            "$defs": defs,
        });
    }

    normalize_openapi_nullable(&mut root);
    Validator::new(&root).unwrap_or_else(|e| panic!("compile schema {name}: {e}"))
}

fn rewrite_component_refs(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(reference)) = map.get("$ref") {
                if let Some(name) = reference.strip_prefix("#/components/schemas/") {
                    return json!({ "$ref": format!("#/$defs/{name}") });
                }
            }
            let mut out = Map::new();
            for (k, v) in map {
                out.insert(k.clone(), rewrite_component_refs(v));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(rewrite_component_refs).collect()),
        other => other.clone(),
    }
}

fn normalize_openapi_nullable(value: &mut Value) {
    match value {
        Value::Object(map) => {
            let nullable = map.get("nullable").and_then(Value::as_bool) == Some(true);
            if nullable {
                map.remove("nullable");
                let mut cleaned = Value::Object(std::mem::take(map));
                normalize_openapi_nullable(&mut cleaned);
                *value = json!({
                    "anyOf": [cleaned, { "type": "null" }]
                });
                return;
            }
            for child in map.values_mut() {
                normalize_openapi_nullable(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                normalize_openapi_nullable(item);
            }
        }
        _ => {}
    }
}

fn assert_valid(validator: &Validator, instance: &Value, label: &str) {
    if let Err(err) = validator.validate(instance) {
        let msgs: Vec<_> = validator
            .iter_errors(instance)
            .map(|e| e.to_string())
            .collect();
        panic!("{label} failed schema validation: {err}; all={msgs:?}\ninstance={instance}");
    }
}

#[test]
fn openapi_document_lists_v1_paths() {
    let doc = openapi_doc();
    assert_eq!(doc["openapi"], "3.0.3");
    for path in [
        "/v1/route",
        "/v1/route/strategies",
        "/v1/responses",
        "/v1/chat/completions",
        "/v1/messages",
        "/v1/sessions/{session_id}/cost",
    ] {
        assert!(
            doc.pointer(&format!("/paths/{path}")).is_some() || doc["paths"].get(path).is_some(),
            "missing path {path}"
        );
    }
}

#[test]
fn openapi_request_fixtures_validate_against_schemas() {
    let doc = openapi_doc();
    let route_req = validator_for_component(&doc, "RouteRequest");
    assert_valid(
        &route_req,
        &json!({
            "messages": [{"role": "user", "content": "hi"}],
            "strategy": "stub"
        }),
        "RouteRequest happy",
    );
    assert_valid(
        &route_req,
        &json!({ "prompt": "hello only" }),
        "RouteRequest prompt-only",
    );

    let responses_req = validator_for_component(&doc, "ResponsesRequest");
    assert_valid(
        &responses_req,
        &json!({ "input": "ping", "strategy": "stub" }),
        "ResponsesRequest",
    );

    let chat_req = validator_for_component(&doc, "ChatCompletionsRequest");
    assert_valid(
        &chat_req,
        &json!({
            "model": "gpt-4.1-mini",
            "messages": [{"role": "user", "content": "hi"}]
        }),
        "ChatCompletionsRequest",
    );

    let messages_req = validator_for_component(&doc, "MessagesRequest");
    assert_valid(
        &messages_req,
        &json!({
            "model": "claude-haiku-4-5",
            "messages": [{"role": "user", "content": "hi"}],
            "max_tokens": 64
        }),
        "MessagesRequest",
    );
}

#[test]
fn openapi_rejects_invalid_route_response() {
    let doc = openapi_doc();
    let route_res = validator_for_component(&doc, "RouteResponse");
    let bad = json!({ "model": "only-model" });
    assert!(
        route_res.validate(&bad).is_err(),
        "incomplete RouteResponse must fail"
    );
}

#[tokio::test]
async fn openapi_live_route_and_strategies_responses_match_schema() {
    let doc = openapi_doc();
    let route_res = validator_for_component(&doc, "RouteResponse");
    let strategies_res = validator_for_component(&doc, "StrategiesResponse");

    let openai_mock = MockServer::start().await;
    let anthropic_mock = MockServer::start().await;
    let providers = Arc::new(ProviderRegistry::with_clients(
        Some(AnthropicClient::new(anthropic_mock.uri()).unwrap()),
        Some(OpenAiClient::new(openai_mock.uri()).unwrap()),
        Some("sk-ant".into()),
        Some("sk-openai".into()),
    ));
    let store = Arc::new(MemoryAuthStore::new());
    let key = store
        .issue_routing_key(Uuid::from_u128(7), "__oa__", "OpenAPI")
        .unwrap();
    let _ = authenticate_routing_token(store.as_ref(), &key)
        .await
        .unwrap();
    let telemetry: Arc<dyn TelemetrySink> = Arc::new(InMemoryTelemetrySink::new());
    let state = AppState {
        auth: Some(store),
        db: None,
        routing: RouteServices::with_baseline("claude-haiku-4-5", "stub"),
        providers,
        telemetry: Some(telemetry),
        analytics: std::sync::Arc::new(router_analytics::NoopEmitter),
        excluded_providers: Default::default(),
        gateway_providers: Default::default(),
    };
    let encryptor: Arc<dyn Encryptor> = Arc::new(Aes256GcmEncryptor::new(&[0x44; 32]));
    let app = build_app(
        state,
        Some(AdminUiState::for_tests("pw", encryptor).expect("admin ui")),
    );

    let route = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/route")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {key}"))
                .body(Body::from(
                    json!({
                        "messages": [{"role": "user", "content": "contract"}],
                        "strategy": "stub"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(route.status(), StatusCode::OK);
    let route_body: Value =
        serde_json::from_slice(&route.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_valid(&route_res, &route_body, "live RouteResponse");

    let strategies = app
        .oneshot(
            Request::builder()
                .uri("/v1/route/strategies")
                .header(header::AUTHORIZATION, format!("Bearer {key}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(strategies.status(), StatusCode::OK);
    let strategies_body: Value =
        serde_json::from_slice(&strategies.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_valid(&strategies_res, &strategies_body, "live StrategiesResponse");
}

use super::*;
use crate::health::AppState;
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use router_auth::{generate_routing_key, MemoryAuthStore};
use router_hmm::DEFAULT_BASELINE_MODEL;
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;
use uuid::Uuid;

#[test]
fn correlation_id_prefers_cf_ray_then_x_request_id() {
    let mut headers = HeaderMap::new();
    headers.insert("cf-ray", HeaderValue::from_static("ray-abc"));
    headers.insert("x-request-id", HeaderValue::from_static("xid-1"));
    assert_eq!(correlation_id(&headers), "ray-abc");

    let mut headers = HeaderMap::new();
    headers.insert("x-request-id", HeaderValue::from_static("xid-2"));
    assert_eq!(correlation_id(&headers), "xid-2");

    let generated = correlation_id(&HeaderMap::new());
    assert!(!generated.is_empty());
    assert_ne!(generated, "xyzzy");
}

fn state_with_key() -> (AppState, String) {
    let store = Arc::new(MemoryAuthStore::new());
    let raw = store
        .issue_routing_key(Uuid::nil(), "__test__", "Test")
        .unwrap();
    let state = AppState {
        auth: Some(store),
        db: None,
        routing: RouteServices::default(),
        providers: std::sync::Arc::new(router_providers::ProviderRegistry::empty()),
        telemetry: None,
        analytics: std::sync::Arc::new(router_analytics::NoopEmitter),
        excluded_providers: Default::default(),
        gateway_providers: Default::default(),
    };
    (state, raw)
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).expect("json")
}

#[tokio::test]
async fn route_requires_auth() {
    let app = crate::router::app_router(AppState::default());
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/route")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"prompt":"hi"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn route_returns_deterministic_stub_decision() {
    let (state, key) = state_with_key();
    let app = crate::router::app_router(state);
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/route")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {key}"))
                .body(Body::from(
                    r#"{"messages":[{"role":"user","content":"hello"}],"strategy":"stub"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(&X_ROUTER_MODEL)
            .and_then(|v| v.to_str().ok()),
        Some(DEFAULT_BASELINE_MODEL)
    );
    let body = body_json(response).await;
    assert_eq!(body["model"], DEFAULT_BASELINE_MODEL);
    assert_eq!(body["provider"], "anthropic");
    assert_eq!(body["reason"], "stub:baseline");
    assert_eq!(body["effort"], "low");
    assert!(body["route_latency_ms"].as_u64().is_some());
    assert_eq!(body["metadata"]["strategy"], "stub");
}

#[tokio::test]
async fn invalid_key_is_unauthorized() {
    let (state, _) = state_with_key();
    let app = crate::router::app_router(state);
    let bogus = generate_routing_key().unwrap();
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/route")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {bogus}"))
                .body(Body::from(r#"{"prompt":"hi"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn force_model_honoured() {
    let (state, key) = state_with_key();
    let app = crate::router::app_router(state);
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/route")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {key}"))
                .body(Body::from(
                    r#"{"prompt":"hi","force_model":"gpt-4.1-mini"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["model"], "gpt-4.1-mini");
    assert_eq!(body["provider"], "openai");
    assert_eq!(body["reason"], "force_model");
}

#[tokio::test]
async fn strategies_endpoint_lists_stub_and_hmm() {
    let (state, key) = state_with_key();
    let app = crate::router::app_router(state);
    let response = app
        .oneshot(
            Request::builder()
                .uri("/v1/route/strategies")
                .header("authorization", format!("Bearer {key}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["default"], "stub");
    let strategies = body["strategies"].as_array().unwrap();
    assert!(strategies.iter().any(|s| s == "stub"));
    assert!(strategies.iter().any(|s| s == "hmm"));
}

#[tokio::test]
async fn hmm_strategy_uses_stub_classifier_without_upstream() {
    let (state, key) = state_with_key();
    let app = crate::router::app_router(state);
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/route")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {key}"))
                .header("x-router-strategy", "hmm")
                .body(Body::from(r#"{"prompt":"hello"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert!(body["model"].as_str().is_some_and(|m| !m.is_empty()));
    assert!(body["provider"].as_str().is_some_and(|p| !p.is_empty()));
    assert!(body["reason"]
        .as_str()
        .is_some_and(|r| r.contains("hmm_selection")));
    assert_eq!(body["metadata"]["strategy"], "hmm");
}

#[test]
fn messages_have_images_detects_multipart_image_parts_only() {
    assert!(!messages_have_images(None));
    assert!(!messages_have_images(Some(&[])));
    let text_only = vec![json!({"role":"user","content":"hi"})];
    assert!(!messages_have_images(Some(&text_only)));
    let image_parts = vec![json!({
        "role":"user",
        "content":[
            {"type":"text","text":"look"},
            {"type":"image_url","image_url":{"url":"https://example.com/a.png"}}
        ]
    })];
    assert!(messages_have_images(Some(&image_parts)));
    let string_content_with_image_word = vec![json!({
        "role":"user",
        "content":"please describe this image"
    })];
    assert!(!messages_have_images(Some(&string_content_with_image_word)));
}

#[test]
fn build_domain_request_sets_tools_and_images_from_body_or_caps() {
    let catalog = router_core::StaticCatalog;
    let tools_body = RouteHttpRequest {
        tools: Some(vec![json!({"type":"function"})]),
        ..RouteHttpRequest::default()
    };
    let with_tools = build_domain_request(&tools_body, &HeaderMap::new(), &catalog);
    assert!(with_tools.has_tools);
    assert!(!with_tools.has_images);

    let caps_body = RouteHttpRequest {
        capabilities: Some(vec!["IMAGES".into(), "tools".into()]),
        ..RouteHttpRequest::default()
    };
    let with_caps = build_domain_request(&caps_body, &HeaderMap::new(), &catalog);
    assert!(with_caps.has_tools);
    assert!(with_caps.has_images);

    let image_msgs = RouteHttpRequest {
        messages: Some(vec![json!({
            "role":"user",
            "content":[{"type":"input_image","image":"…"}]
        })]),
        ..RouteHttpRequest::default()
    };
    let with_msgs = build_domain_request(&image_msgs, &HeaderMap::new(), &catalog);
    assert!(with_msgs.has_images);
    assert!(!with_msgs.has_tools);
}

#[test]
fn select_strategy_accepts_aliases_and_rejects_unknown() {
    let routing = RouteServices::default();
    assert!(select_strategy(&routing, "stub").is_ok());
    assert!(select_strategy(&routing, "baseline").is_ok());
    assert!(select_strategy(&routing, "hmm").is_ok());
    assert!(select_strategy(&routing, "hmm_stub").is_ok());
    assert!(select_strategy(&routing, "nope").is_err());
}

#[test]
fn resolve_strategy_name_falls_back_on_empty_body_or_header() {
    // Deleting `!` on empty checks would treat "" as a real strategy.
    let body_empty = RouteHttpRequest {
        strategy: Some("   ".into()),
        ..RouteHttpRequest::default()
    };
    let mut headers = HeaderMap::new();
    assert_eq!(resolve_strategy_name(&body_empty, &headers, "Stub"), "stub");

    headers.insert(X_ROUTER_STRATEGY, HeaderValue::from_static("  "));
    assert_eq!(
        resolve_strategy_name(&RouteHttpRequest::default(), &headers, "HMM"),
        "hmm"
    );

    let body = RouteHttpRequest {
        strategy: Some("HMM_Stub".into()),
        ..RouteHttpRequest::default()
    };
    assert_eq!(resolve_strategy_name(&body, &headers, "stub"), "hmm_stub");

    headers.insert(X_ROUTER_STRATEGY, HeaderValue::from_static("Baseline"));
    assert_eq!(
        resolve_strategy_name(&RouteHttpRequest::default(), &headers, "hmm"),
        "baseline"
    );
}

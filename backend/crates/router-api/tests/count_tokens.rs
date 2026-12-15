//! `count_tokens` gateway / exclusion policy (upstream `b276f80`).

use std::collections::HashSet;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use router_api::{build_app, AppState, RouteServices};
use router_auth::{authenticate_routing_token, MemoryAuthStore};
use router_providers::{
    AnthropicClient, OpenAiClient, ProviderRegistry, PROVIDER_ANTHROPIC,
    PROVIDER_ANTHROPIC_GATEWAY, PROVIDER_OPENAI_GATEWAY,
};
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const BODY: &str =
    r#"{"model":"claude-sonnet-4-6","messages":[{"role":"user","content":"hello world"}]}"#;

async fn authed_app(mut state: AppState) -> (axum::Router, String) {
    let store = Arc::new(MemoryAuthStore::new());
    let key = store
        .issue_routing_key(Uuid::from_u128(7), "count", "Count")
        .unwrap();
    let _ = authenticate_routing_token(store.as_ref(), &key)
        .await
        .unwrap();
    state.auth = Some(store);
    (build_app(state, None), key)
}

fn base_state(providers: ProviderRegistry) -> AppState {
    AppState {
        auth: None,
        db: None,
        routing: RouteServices::default(),
        providers: Arc::new(providers),
        telemetry: None,
        analytics: Arc::new(router_analytics::NoopEmitter),
        excluded_providers: Default::default(),
        gateway_providers: Default::default(),
    }
}

async fn post_count_tokens(app: axum::Router, key: &str, body: &str) -> (StatusCode, Value) {
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/messages/count_tokens")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {key}"))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(json!({}));
    (status, value)
}

#[tokio::test]
async fn byok_gateway_key_never_reaches_upstream() {
    for gateway in [PROVIDER_ANTHROPIC_GATEWAY, PROVIDER_OPENAI_GATEWAY] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages/count_tokens"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"input_tokens": 1})))
            .expect(0)
            .mount(&server)
            .await;

        let providers = ProviderRegistry::with_clients(
            Some(AnthropicClient::new(server.uri()).unwrap()),
            Some(OpenAiClient::new(server.uri()).unwrap()),
            Some("sk-ant".into()),
            Some("sk-oai".into()),
        );
        let mut state = base_state(providers);
        state.gateway_providers = HashSet::from([gateway.to_string()]);
        let (app, key) = authed_app(state).await;
        let (status, body) = post_count_tokens(app, &key, BODY).await;
        assert_eq!(status, StatusCode::OK, "gateway={gateway}");
        assert!(body["input_tokens"].as_u64().unwrap() > 0);
    }
}

#[tokio::test]
async fn excluded_anthropic_never_reaches_upstream() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages/count_tokens"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"input_tokens": 1})))
        .expect(0)
        .mount(&server)
        .await;

    let providers = ProviderRegistry::with_clients(
        Some(AnthropicClient::new(server.uri()).unwrap()),
        Some(OpenAiClient::new(server.uri()).unwrap()),
        Some("sk-ant".into()),
        Some("sk-oai".into()),
    );
    let mut state = base_state(providers);
    state.excluded_providers = HashSet::from([PROVIDER_ANTHROPIC.to_string()]);
    let (app, key) = authed_app(state).await;
    let (status, body) = post_count_tokens(app, &key, BODY).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["input_tokens"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn other_provider_exclusion_still_reaches_upstream() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages/count_tokens"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"input_tokens": 77})))
        .expect(1)
        .mount(&server)
        .await;

    let providers = ProviderRegistry::with_clients(
        Some(AnthropicClient::new(server.uri()).unwrap()),
        Some(OpenAiClient::new(server.uri()).unwrap()),
        Some("sk-ant".into()),
        Some("sk-oai".into()),
    );
    let mut state = base_state(providers);
    state.excluded_providers = HashSet::from(["openai".to_string()]);
    let (app, key) = authed_app(state).await;
    let (status, body) = post_count_tokens(app, &key, BODY).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["input_tokens"], 77);
}

#[tokio::test]
async fn routing_model_never_reaches_upstream() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages/count_tokens"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"input_tokens": 1})))
        .expect(0)
        .mount(&server)
        .await;

    let providers = ProviderRegistry::with_clients(
        Some(AnthropicClient::new(server.uri()).unwrap()),
        Some(OpenAiClient::new(server.uri()).unwrap()),
        Some("sk-ant".into()),
        Some("sk-oai".into()),
    );
    let (app, key) = authed_app(base_state(providers)).await;
    let body = r#"{"model":"weave-auto","messages":[{"role":"user","content":"hello world"}]}"#;
    let (status, value) = post_count_tokens(app, &key, body).await;
    assert_eq!(status, StatusCode::OK);
    assert!(value["input_tokens"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn client_fault_is_not_local_estimate() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages/count_tokens"))
        .respond_with(ResponseTemplate::new(400).set_body_string("bad request"))
        .expect(1)
        .mount(&server)
        .await;

    let providers = ProviderRegistry::with_clients(
        Some(AnthropicClient::new(server.uri()).unwrap()),
        Some(OpenAiClient::new(server.uri()).unwrap()),
        Some("sk-ant".into()),
        Some("sk-oai".into()),
    );
    let (app, key) = authed_app(base_state(providers)).await;
    let (status, value) = post_count_tokens(app, &key, BODY).await;
    assert_ne!(status, StatusCode::OK);
    assert!(
        value.get("input_tokens").is_none(),
        "client fault must not become local estimate: {value}"
    );
}

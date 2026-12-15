//! Model path validation + Anthropic models passthrough (upstream `b276f80`).

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use router_api::{build_app, AppState, RouteServices};
use router_auth::{authenticate_routing_token, MemoryAuthStore};
use router_providers::{AnthropicClient, OpenAiClient, ProviderRegistry};
use serde_json::json;
use tower::ServiceExt;
use uuid::Uuid;
use wiremock::matchers::{method, path as wire_path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn authed_app(providers: ProviderRegistry) -> (axum::Router, String) {
    let store = Arc::new(MemoryAuthStore::new());
    let key = store
        .issue_routing_key(Uuid::from_u128(42), "models", "Models")
        .unwrap();
    let _ = authenticate_routing_token(store.as_ref(), &key)
        .await
        .unwrap();
    let state = AppState {
        auth: Some(store),
        db: None,
        routing: RouteServices::default(),
        providers: Arc::new(providers),
        telemetry: None,
        analytics: Arc::new(router_analytics::NoopEmitter),
        excluded_providers: Default::default(),
        gateway_providers: Default::default(),
    };
    (build_app(state, None), key)
}

#[tokio::test]
async fn model_lookup_rejects_ids_that_escape_path() {
    let providers = ProviderRegistry::with_clients(
        Some(AnthropicClient::new("http://127.0.0.1:9").unwrap()),
        Some(OpenAiClient::new("http://127.0.0.1:9").unwrap()),
        Some("sk-ant".into()),
        Some("sk-oai".into()),
    );
    let (app, key) = authed_app(providers).await;

    // Single-segment values Axum will bind to `{model}` after decode.
    let targets = [
        "..",
        "claude-sonnet-4-6..",
        "claude%5Csonnet",
        "claude%252Fsonnet",
        "claude%23frag",
        "%3Flimit=1000",
    ];
    for model in targets {
        let uri = format!("/v1/models/{model}");
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&uri)
                    .header(header::AUTHORIZATION, format!("Bearer {key}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "uri={uri}");
        let body = String::from_utf8(
            response
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(body.contains("not_found_error"), "uri={uri} body={body}");
    }
}

#[tokio::test]
async fn model_lookup_forwards_valid_ids() {
    let server = MockServer::start().await;
    for id in [
        "claude-sonnet-4-6",
        "claude-3-5-sonnet-20241022",
        "claude-opus-4.5",
        "anthropic.claude-3-5-sonnet-20241022-v2:0",
        "claude-sonnet-4-5@20250929",
    ] {
        Mock::given(method("GET"))
            .and(wire_path(format!("/v1/models/{id}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": id })))
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(wire_path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [] })))
        .mount(&server)
        .await;

    let providers = ProviderRegistry::with_clients(
        Some(AnthropicClient::new(server.uri()).unwrap()),
        Some(OpenAiClient::new(server.uri()).unwrap()),
        Some("sk-ant".into()),
        Some("sk-oai".into()),
    );
    let (app, key) = authed_app(providers).await;

    for target in [
        "/v1/models",
        "/v1/models/claude-sonnet-4-6",
        "/v1/models/claude-3-5-sonnet-20241022",
        "/v1/models/claude-opus-4.5",
        "/v1/models/anthropic.claude-3-5-sonnet-20241022-v2:0",
        "/v1/models/claude-sonnet-4-5@20250929",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(target)
                    .header(header::AUTHORIZATION, format!("Bearer {key}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "uri={target}");
        let body = String::from_utf8(
            response
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(
            body.contains("data") || body.contains("\"id\""),
            "uri={target} body={body}"
        );
        assert!(!body.is_empty(), "uri={target} empty body");
    }
}

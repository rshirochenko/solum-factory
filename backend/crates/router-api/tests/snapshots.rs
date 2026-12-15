//! `insta` snapshot tests for API responses and routing decisions.
//!
//! Snapshots live under `tests/snapshots/` and are reviewed in PRs.
//! Latency and UUIDs are redacted for stability.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use insta::{assert_json_snapshot, with_settings};
use router_api::{build_app, AppState, RouteServices, X_ROUTER_MODEL};
use router_auth::{authenticate_routing_token, Aes256GcmEncryptor, Encryptor, MemoryAuthStore};
use router_providers::{AnthropicClient, OpenAiClient, ProviderRegistry};
use router_telemetry::{InMemoryTelemetrySink, TelemetrySink};
use router_ui::AdminUiState;
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;
use wiremock::MockServer;

const ADMIN_PASSWORD: &str = "snapshot-admin-password";

struct SnapEnv {
    app: axum::Router,
    key: String,
}

async fn snap_env() -> SnapEnv {
    let openai_mock = MockServer::start().await;
    let anthropic_mock = MockServer::start().await;
    let openai = OpenAiClient::new(openai_mock.uri()).unwrap();
    let anthropic = AnthropicClient::new(anthropic_mock.uri()).unwrap();
    let providers = Arc::new(ProviderRegistry::with_clients(
        Some(anthropic),
        Some(openai),
        Some("sk-ant-snap".into()),
        Some("sk-openai-snap".into()),
    ));

    let store = Arc::new(MemoryAuthStore::new());
    let installation_id = Uuid::from_u128(65);
    let key = store
        .issue_routing_key(installation_id, "__snap__", "Snapshot")
        .unwrap();
    let _ = authenticate_routing_token(store.as_ref(), &key)
        .await
        .expect("resolve snap key");

    let telemetry = Arc::new(InMemoryTelemetrySink::new());
    let telemetry_dyn: Arc<dyn TelemetrySink> = telemetry;

    let state = AppState {
        auth: Some(store),
        db: None,
        routing: RouteServices::with_baseline("claude-haiku-4-5", "stub"),
        providers,
        telemetry: Some(telemetry_dyn),
        analytics: std::sync::Arc::new(router_analytics::NoopEmitter),
        excluded_providers: Default::default(),
        gateway_providers: Default::default(),
    };

    let encryptor: Arc<dyn Encryptor> = Arc::new(Aes256GcmEncryptor::new(&[0x33; 32]));
    let admin = AdminUiState::for_tests(ADMIN_PASSWORD, encryptor).expect("admin ui");

    SnapEnv {
        app: build_app(state, Some(admin)),
        key,
    }
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).expect("json body")
}

fn redact_route(mut body: Value) -> Value {
    if let Some(obj) = body.as_object_mut() {
        obj.insert("route_latency_ms".into(), json!(0));
    }
    body
}

#[tokio::test]
async fn snapshot_validate_response() {
    let env = snap_env().await;
    let response = env
        .app
        .oneshot(
            Request::builder()
                .uri("/validate")
                .header(header::AUTHORIZATION, format!("Bearer {}", env.key))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    with_settings!({ sort_maps => true }, {
        assert_json_snapshot!("validate_ok", body, {
            ".installation.id" => "[uuid]",
        });
    });
}

#[tokio::test]
async fn snapshot_stub_route_decision() {
    let env = snap_env().await;
    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/route")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {}", env.key))
                .body(Body::from(
                    json!({
                        "messages": [{"role": "user", "content": "snapshot stub prompt"}],
                        "strategy": "stub"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let model = response
        .headers()
        .get(&X_ROUTER_MODEL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let body = redact_route(body_json(response).await);
    assert_eq!(body["model"], model);
    with_settings!({ sort_maps => true }, {
        assert_json_snapshot!("route_stub_decision", body);
    });
}

#[tokio::test]
async fn snapshot_strategies_list() {
    let env = snap_env().await;
    let response = env
        .app
        .oneshot(
            Request::builder()
                .uri("/v1/route/strategies")
                .header(header::AUTHORIZATION, format!("Bearer {}", env.key))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    with_settings!({ sort_maps => true }, {
        assert_json_snapshot!("route_strategies", body);
    });
}

#[tokio::test]
async fn snapshot_healthz() {
    let env = snap_env().await;
    let response = env
        .app
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_json_snapshot!("healthz", body);
}

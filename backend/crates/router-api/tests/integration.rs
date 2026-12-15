//! Integration / e2e suite: Axum router + Postgres + wiremock providers.
//!
//! Requires `DATABASE_URL`. CI sets it via a Postgres service. Locally:
//! `docker compose -f backend/docker-compose.yml up -d postgres` then
//! `DATABASE_URL=postgresql://router:router@localhost:5433/router?sslmode=disable`.
//!
//! When `EXPAND_TESTS_REQUIRE_DB=1` (CI), missing `DATABASE_URL` fails hard.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use router_api::{build_app, AppState, RouteServices};
use router_auth::{api_token_fingerprint, generate_routing_key, Aes256GcmEncryptor, Encryptor};
use router_db::{
    create_api_key, ensure_installation, CreateApiKey, CreateInstallation, DbAuthStore,
    PostgresTelemetrySink,
};
use router_providers::{AnthropicClient, OpenAiClient, ProviderRegistry};
use router_telemetry::TelemetrySink;
use router_ui::AdminUiState;
use serde_json::{json, Value};
use tower::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ADMIN_PASSWORD: &str = "integration-admin-password";

fn require_database_url() -> Option<String> {
    match std::env::var("DATABASE_URL") {
        Ok(url) if !url.is_empty() => Some(url),
        _ if std::env::var("EXPAND_TESTS_REQUIRE_DB").ok().as_deref() == Some("1") => {
            panic!("EXPAND_TESTS_REQUIRE_DB=1 but DATABASE_URL is unset");
        }
        _ => {
            eprintln!("skipping postgres integration: DATABASE_URL unset");
            None
        }
    }
}

struct IntegrationEnv {
    app: axum::Router,
    key: String,
    openai_mock: MockServer,
    #[allow(dead_code)]
    anthropic_mock: MockServer,
}

async fn integration_env() -> Option<IntegrationEnv> {
    let url = require_database_url()?;
    let pool = router_db::connect_and_migrate(&url)
        .await
        .expect("connect_and_migrate");

    let openai_mock = MockServer::start().await;
    let anthropic_mock = MockServer::start().await;
    let openai = OpenAiClient::new(openai_mock.uri()).unwrap();
    let anthropic = AnthropicClient::new(anthropic_mock.uri()).unwrap();
    let providers = Arc::new(ProviderRegistry::with_clients(
        Some(anthropic),
        Some(openai),
        Some("sk-ant-integration".into()),
        Some("sk-openai-integration".into()),
    ));

    let installation = ensure_installation(
        &pool,
        CreateInstallation {
            // model_router_installations.external_id is varchar(36).
            external_id: uuid::Uuid::new_v4().to_string(),
            name: "Integration".into(),
            created_by: Some("integration-test".into()),
        },
    )
    .await
    .expect("ensure installation");

    let raw_token = generate_routing_key().unwrap();
    let (key_hash, key_prefix, key_suffix) = api_token_fingerprint(&raw_token);
    create_api_key(
        &pool,
        CreateApiKey {
            installation_id: installation.id,
            external_id: installation.external_id.clone(),
            name: Some("Integration".into()),
            key_prefix,
            key_hash,
            key_suffix,
            scope: "routing".into(),
            created_by: Some("integration-test".into()),
        },
    )
    .await
    .expect("create api key");

    let auth = Arc::new(DbAuthStore::new(pool.clone()));
    let telemetry: Arc<dyn TelemetrySink> = Arc::new(PostgresTelemetrySink::new(pool.clone()));

    let state = AppState {
        auth: Some(auth),
        db: Some(pool),
        routing: RouteServices::with_baseline("claude-haiku-4-5", "stub"),
        providers,
        telemetry: Some(telemetry),
        analytics: std::sync::Arc::new(router_analytics::NoopEmitter),
        excluded_providers: Default::default(),
        gateway_providers: Default::default(),
    };

    let encryptor: Arc<dyn Encryptor> = Arc::new(Aes256GcmEncryptor::new(&[0x22; 32]));
    let admin = AdminUiState::for_tests(ADMIN_PASSWORD, encryptor).expect("admin ui");

    Some(IntegrationEnv {
        app: build_app(state, Some(admin)),
        key: raw_token,
        openai_mock,
        anthropic_mock,
    })
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).expect("json body")
}

fn auth(key: &str) -> String {
    format!("Bearer {key}")
}

#[tokio::test]
async fn integration_startupz_database_ok() {
    let Some(env) = integration_env().await else {
        return;
    };
    let response = env
        .app
        .oneshot(
            Request::builder()
                .uri("/startupz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["database"], "ok");
}

#[tokio::test]
async fn integration_validate_and_route_with_postgres_auth() {
    let Some(env) = integration_env().await else {
        return;
    };

    let ok = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/validate")
                .header(header::AUTHORIZATION, auth(&env.key))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    let body = body_json(ok).await;
    assert_eq!(body["valid"], true);
    assert_eq!(body["installation"]["name"], "Integration");

    let route = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/route")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, auth(&env.key))
                .body(Body::from(
                    json!({
                        "messages": [{"role": "user", "content": "integration hello"}],
                        "strategy": "stub"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(route.status(), StatusCode::OK);
    let decision = body_json(route).await;
    assert_eq!(decision["model"], "claude-haiku-4-5");
    assert!(!decision["provider"].as_str().unwrap_or("").is_empty());
}

#[tokio::test]
async fn integration_chat_completions_wiremock_plus_postgres_session_cost() {
    let Some(env) = integration_env().await else {
        return;
    };

    // Non-stream proxy path (wiremock).
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "chatcmpl_integration",
            "object": "chat.completion",
            "model": "gpt-4.1-mini",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "integration-pong"},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 4, "completion_tokens": 2, "total_tokens": 6}
        })))
        .up_to_n_times(1)
        .mount(&env.openai_mock)
        .await;

    let session_id = format!("integration-{}", uuid::Uuid::new_v4());
    let chat = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, auth(&env.key))
                .header("x-session-id", &session_id)
                .body(Body::from(
                    json!({
                        "model": "gpt-4.1-mini",
                        "messages": [{"role": "user", "content": "hi"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(chat.status(), StatusCode::OK);
    let chat_body = body_json(chat).await;
    assert_eq!(
        chat_body["choices"][0]["message"]["content"],
        "integration-pong"
    );

    // Streaming path persists telemetry to Postgres (non-stream currently does not).
    let sse = concat!(
        "data: {\"id\":\"chatcmpl_i\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4.1-mini\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl_i\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4.1-mini\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":2,\"total_tokens\":6}}\n\n",
        "data: [DONE]\n\n",
    );
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .up_to_n_times(1)
        .mount(&env.openai_mock)
        .await;

    let stream = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, auth(&env.key))
                .header("x-session-id", &session_id)
                .body(Body::from(
                    json!({
                        "model": "gpt-4.1-mini",
                        "stream": true,
                        "messages": [{"role": "user", "content": "hi"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stream.status(), StatusCode::OK);
    let stream_text = body_json_or_text(stream).await;
    assert!(
        stream_text.contains("chat.completion.chunk") || stream_text.contains("[DONE]"),
        "sse body: {stream_text}"
    );

    // Allow spawned telemetry persist task to commit.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let cost = env
        .app
        .oneshot(
            Request::builder()
                .uri(format!("/v1/sessions/{session_id}/cost"))
                .header(header::AUTHORIZATION, auth(&env.key))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cost.status(), StatusCode::OK);
    let cost_body = body_json(cost).await;
    assert_eq!(cost_body["session_id"], session_id);
    assert!(
        cost_body["request_count"].as_u64().unwrap_or(0) >= 1,
        "expected persisted stream telemetry, got {cost_body}"
    );
}

async fn body_json_or_text(response: axum::response::Response) -> String {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap_or_default()
}

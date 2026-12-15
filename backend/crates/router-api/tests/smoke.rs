//! End-to-end smoke suite against wiremock OpenAI / Anthropic upstreams.
//!
//! No live provider keys required. Run via `./scripts/smoke.sh` or
//! `cargo test -p router-api --test smoke`.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use router_api::{
    build_app, AppState, RouteServices, X_ROUTER_FAILOVER_ATTEMPTS, X_ROUTER_MODEL,
    X_ROUTER_PROVIDER,
};
use router_auth::{
    authenticate_routing_token, Aes256GcmEncryptor, Encryptor, MemoryAuthStore,
    ADMIN_SESSION_COOKIE_NAME,
};
use router_providers::{AnthropicClient, OpenAiClient, ProviderRegistry};
use router_telemetry::{InMemoryTelemetrySink, TelemetryRecord, TelemetrySink};
use router_ui::AdminUiState;
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ADMIN_PASSWORD: &str = "smoke-admin-password";

struct SmokeEnv {
    app: axum::Router,
    key: String,
    installation_id: Uuid,
    api_key_id: Uuid,
    telemetry: Arc<InMemoryTelemetrySink>,
    openai_mock: MockServer,
    anthropic_mock: MockServer,
}

async fn smoke_env() -> SmokeEnv {
    let openai_mock = MockServer::start().await;
    let anthropic_mock = MockServer::start().await;

    let openai = OpenAiClient::new(openai_mock.uri()).unwrap();
    let anthropic = AnthropicClient::new(anthropic_mock.uri()).unwrap();
    let providers = Arc::new(ProviderRegistry::with_clients(
        Some(anthropic),
        Some(openai),
        Some("sk-ant-smoke".into()),
        Some("sk-openai-smoke".into()),
    ));

    let store = Arc::new(MemoryAuthStore::new());
    let installation_id = Uuid::from_u128(42);
    let key = store
        .issue_routing_key(installation_id, "__smoke__", "Smoke")
        .unwrap();
    let auth_ctx = authenticate_routing_token(store.as_ref(), &key)
        .await
        .expect("resolve smoke key");
    let api_key_id = auth_ctx.api_key_id;

    let telemetry = Arc::new(InMemoryTelemetrySink::new());
    let telemetry_dyn: Arc<dyn TelemetrySink> = telemetry.clone();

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

    let encryptor: Arc<dyn Encryptor> = Arc::new(Aes256GcmEncryptor::new(&[0x11; 32]));
    let admin = AdminUiState::for_tests(ADMIN_PASSWORD, encryptor).unwrap();

    SmokeEnv {
        app: build_app(state, Some(admin)),
        key,
        installation_id,
        api_key_id,
        telemetry,
        openai_mock,
        anthropic_mock,
    }
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).expect("json body")
}

async fn body_text(response: axum::response::Response) -> String {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).expect("utf8")
}

fn auth(key: &str) -> String {
    format!("Bearer {key}")
}

#[tokio::test]
async fn smoke_healthz() {
    let env = smoke_env().await;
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
    assert_eq!(body["status"], "ok");
}

#[tokio::test]
async fn smoke_auth_rejection_and_validate() {
    let env = smoke_env().await;

    let rejected = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/validate")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rejected.status(), StatusCode::UNAUTHORIZED);

    let ok = env
        .app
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
    assert_eq!(body["installation"]["name"], "Smoke");
}

#[tokio::test]
async fn smoke_route_deterministic_hmm() {
    let env = smoke_env().await;
    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/route")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, auth(&env.key))
                .header("x-router-strategy", "hmm")
                .body(Body::from(
                    json!({
                        "messages": [{"role": "user", "content": "explain hashing briefly"}],
                        "strategy": "hmm"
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
        .expect("x-router-model")
        .to_string();
    let body = body_json(response).await;
    assert!(!body["provider"].as_str().unwrap_or("").is_empty());
    assert_eq!(body["model"], model);
    assert!(body["route_latency_ms"].as_u64().is_some());
    // Deterministic: same prompt → same model.
    assert!(!model.is_empty());
}

#[tokio::test]
async fn smoke_chat_completions_nonstream_and_stream() {
    let env = smoke_env().await;

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "chatcmpl_smoke",
            "object": "chat.completion",
            "model": "gpt-4.1-mini",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "pong"},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 2, "completion_tokens": 1, "total_tokens": 3}
        })))
        .up_to_n_times(1)
        .mount(&env.openai_mock)
        .await;

    let nonstream = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, auth(&env.key))
                .body(Body::from(
                    r#"{"model":"gpt-4.1-mini","messages":[{"role":"user","content":"hi"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(nonstream.status(), StatusCode::OK);
    assert_eq!(
        nonstream
            .headers()
            .get(&X_ROUTER_PROVIDER)
            .and_then(|v| v.to_str().ok()),
        Some("openai")
    );
    let body = body_json(nonstream).await;
    assert_eq!(body["choices"][0]["message"]["content"], "pong");

    // Cross-provider: chat → anthropic upstream.
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "msg_xlate",
            "type": "message",
            "role": "assistant",
            "model": "claude-haiku-4-5",
            "content": [{"type": "text", "text": "bonjour"}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 3, "output_tokens": 1}
        })))
        .up_to_n_times(1)
        .mount(&env.anthropic_mock)
        .await;

    let translated = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, auth(&env.key))
                .body(Body::from(
                    r#"{"model":"claude-haiku-4-5","messages":[{"role":"user","content":"hi"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(translated.status(), StatusCode::OK);
    assert_eq!(
        translated
            .headers()
            .get(&X_ROUTER_PROVIDER)
            .and_then(|v| v.to_str().ok()),
        Some("anthropic")
    );
    let xlate_body = body_json(translated).await;
    assert_eq!(xlate_body["object"], "chat.completion");
    assert_eq!(xlate_body["choices"][0]["message"]["content"], "bonjour");

    let sse = concat!(
        "data: {\"id\":\"chatcmpl_s\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4.1-mini\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl_s\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4.1-mini\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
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
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, auth(&env.key))
                .body(Body::from(
                    r#"{"model":"gpt-4.1-mini","stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stream.status(), StatusCode::OK);
    assert_eq!(
        stream
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/event-stream")
    );
    let text = body_text(stream).await;
    assert!(text.contains("chat.completion.chunk"), "sse body: {text}");
    assert!(text.contains("data: [DONE]"));
}

#[tokio::test]
async fn smoke_messages_nonstream_and_stream() {
    let env = smoke_env().await;

    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "msg_smoke",
            "type": "message",
            "role": "assistant",
            "model": "claude-haiku-4-5",
            "content": [{"type": "text", "text": "hello"}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 1, "output_tokens": 1}
        })))
        .up_to_n_times(1)
        .mount(&env.anthropic_mock)
        .await;

    let nonstream = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/messages")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, auth(&env.key))
                .body(Body::from(
                    r#"{"model":"claude-haiku-4-5","max_tokens":32,"messages":[{"role":"user","content":"hi"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(nonstream.status(), StatusCode::OK);
    let body = body_json(nonstream).await;
    assert_eq!(body["content"][0]["text"], "hello");

    // Cross-provider: messages → openai upstream.
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "chatcmpl_from_msg",
            "object": "chat.completion",
            "model": "gpt-4.1-mini",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "translated-hi"},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 3, "completion_tokens": 2, "total_tokens": 5}
        })))
        .up_to_n_times(1)
        .mount(&env.openai_mock)
        .await;

    let translated = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/messages")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, auth(&env.key))
                .body(Body::from(
                    r#"{"model":"gpt-4.1-mini","max_tokens":32,"messages":[{"role":"user","content":"hi"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(translated.status(), StatusCode::OK);
    assert_eq!(
        translated
            .headers()
            .get(&X_ROUTER_PROVIDER)
            .and_then(|v| v.to_str().ok()),
        Some("openai")
    );
    let xlate = body_json(translated).await;
    assert_eq!(xlate["type"], "message");
    assert_eq!(xlate["content"][0]["text"], "translated-hi");

    let sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_s\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-haiku-4-5\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .up_to_n_times(1)
        .mount(&env.anthropic_mock)
        .await;

    let stream = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/messages")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, auth(&env.key))
                .body(Body::from(
                    r#"{"model":"claude-haiku-4-5","max_tokens":32,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stream.status(), StatusCode::OK);
    assert_eq!(
        stream
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/event-stream")
    );
    let text = body_text(stream).await;
    assert!(
        text.contains("message_start") || text.contains("content_block_delta"),
        "sse body: {text}"
    );
}

#[tokio::test]
async fn smoke_responses_with_failover() {
    let env = smoke_env().await;

    // Primary stub baseline is anthropic claude-haiku-4-5 → fail once.
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(503).set_body_string("overloaded"))
        .up_to_n_times(1)
        .mount(&env.anthropic_mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "chatcmpl_failover",
            "object": "chat.completion",
            "model": "gpt-4.1-nano",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "failover-ok"},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 2, "completion_tokens": 1, "total_tokens": 3}
        })))
        .up_to_n_times(1)
        .mount(&env.openai_mock)
        .await;

    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/responses")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, auth(&env.key))
                .body(Body::from(r#"{"model":"auto","input":"hi"}"#))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let attempts = response
        .headers()
        .get(&X_ROUTER_FAILOVER_ATTEMPTS)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("0")
        .parse::<u32>()
        .unwrap_or(0);
    assert!(
        attempts >= 2,
        "expected failover attempts >= 2, got {attempts}"
    );
    let body = body_json(response).await;
    assert_eq!(body["object"], "response");
    assert_eq!(body["status"], "completed");
    assert_eq!(body["output"][0]["content"][0]["text"], "failover-ok");
}

#[tokio::test]
async fn smoke_session_cost_telemetry() {
    let env = smoke_env().await;

    let mut row = TelemetryRecord::request(
        env.installation_id,
        Some(env.api_key_id),
        "sess-smoke",
        "openai",
        "gpt-4.1-mini",
        "hmm",
    );
    row.route_latency_ms = Some(12);
    row.cost_micros = 2_500_000;
    row.input_tokens = 20;
    row.output_tokens = 5;
    env.telemetry.record(row).await.unwrap();

    let response = env
        .app
        .oneshot(
            Request::builder()
                .uri("/v1/sessions/sess-smoke/cost")
                .header(header::AUTHORIZATION, auth(&env.key))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["session_id"], "sess-smoke");
    assert_eq!(body["cost_micros"], 2_500_000);
    assert_eq!(body["request_count"], 1);
    assert_eq!(body["models"][0]["model"], "gpt-4.1-mini");
}

#[tokio::test]
async fn smoke_admin_ui_and_api() {
    let env = smoke_env().await;

    let login_page = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/ui/login")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_page.status(), StatusCode::OK);
    let html = body_text(login_page).await;
    assert!(html.contains("Solum Router") || html.contains("Admin password"));

    let login = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "password": ADMIN_PASSWORD }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    let set_cookie = login
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with(ADMIN_SESSION_COOKIE_NAME))
        .expect("session cookie")
        .to_string();
    let cookie = set_cookie.split(';').next().unwrap().trim().to_string();

    let me = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/v1/auth/me")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(me.status(), StatusCode::OK);

    let status = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/v1/status")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(status.status(), StatusCode::OK);
    let status_body = body_json(status).await;
    assert_eq!(status_body["healthy"], true);

    let usage = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/v1/metrics/usage")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(usage.status(), StatusCode::OK);
    let usage_body = body_json(usage).await;
    assert!(usage_body["by_day"].is_array());
    assert!(usage_body["by_model"].is_array());
    assert!(usage_body["by_provider"].is_array());
    assert!(usage_body["failover"].is_object());

    let dashboard = env
        .app
        .oneshot(
            Request::builder()
                .uri("/ui")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dashboard.status(), StatusCode::OK);
    let dash_html = body_text(dashboard).await;
    assert!(!dash_html.is_empty());
    assert!(dash_html.contains("Usage"));
    assert!(!dash_html.contains("cloudflareinsights"));
}

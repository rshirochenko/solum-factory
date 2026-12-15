use super::*;
use std::sync::Arc;

use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use router_auth::MemoryAuthStore;
use router_providers::{AnthropicClient, OpenAiClient, ProviderRegistry};
use serde_json::json;
use tower::ServiceExt;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::route::RouteServices;
use crate::router::app_router;

struct TestEnv {
    app: axum::Router,
    key: String,
    installation_id: Uuid,
    api_key_id: Uuid,
    telemetry: Arc<router_telemetry::InMemoryTelemetrySink>,
    openai_mock: MockServer,
    anthropic_mock: MockServer,
}

async fn test_env() -> TestEnv {
    let openai_mock = MockServer::start().await;
    let anthropic_mock = MockServer::start().await;

    let openai = OpenAiClient::new(openai_mock.uri()).unwrap();
    let anthropic = AnthropicClient::new(anthropic_mock.uri()).unwrap();
    let providers = Arc::new(ProviderRegistry::with_clients(
        Some(anthropic),
        Some(openai),
        Some("sk-ant-test".into()),
        Some("sk-openai-test".into()),
    ));

    let store = Arc::new(MemoryAuthStore::new());
    let installation_id = Uuid::nil();
    let key = store
        .issue_routing_key(installation_id, "__test__", "Test")
        .unwrap();
    let api_key_id = router_auth::authenticate_routing_token(store.as_ref(), &key)
        .await
        .expect("resolve test key")
        .api_key_id;
    let telemetry = Arc::new(router_telemetry::InMemoryTelemetrySink::new());
    let telemetry_dyn: Arc<dyn router_telemetry::TelemetrySink> = telemetry.clone();
    let state = AppState {
        auth: Some(store),
        db: None,
        routing: RouteServices::default(),
        providers,
        telemetry: Some(telemetry_dyn),
        analytics: Arc::new(router_analytics::NoopEmitter),
        excluded_providers: Default::default(),
        gateway_providers: Default::default(),
    };

    TestEnv {
        app: app_router(state),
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
    serde_json::from_slice(&bytes).expect("json")
}

async fn body_text(response: axum::response::Response) -> String {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).expect("utf8")
}

#[tokio::test]
async fn emit_nonstream_completed_records_request_completed() {
    let q = Arc::new(router_analytics::QueuedEmitter::new());
    let state = AppState {
        analytics: q.clone(),
        ..AppState::default()
    };
    let auth = AuthContext {
        installation_id: Uuid::from_u128(1),
        installation_external_id: "ext".into(),
        installation_name: "Test".into(),
        api_key_id: Uuid::from_u128(99),
        api_key_scope: "routing".into(),
    };
    emit_nonstream_completed(
        &state,
        &auth,
        "gpt-4.1-mini",
        "openai",
        7,
        "/v1/chat/completions",
    );
    let snap = q.snapshot().await;
    assert_eq!(snap.len(), 1);
    assert_eq!(snap[0].name.as_str(), "request_completed");
    assert_eq!(snap[0].properties["route"], "/v1/chat/completions");
    assert_eq!(snap[0].properties["latency_ms"], 7);
    assert_eq!(
        snap[0].distinct_id,
        router_analytics::hash_distinct_id(&auth.api_key_id.to_string())
    );
}

#[tokio::test]
async fn chat_completions_requires_rk_key() {
    let env = test_env().await;
    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"model":"gpt-4.1-mini","messages":[{"role":"user","content":"hi"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn messages_requires_rk_key() {
    let env = test_env().await;
    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/messages")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"model":"claude-haiku-4-5","max_tokens":16,"messages":[{"role":"user","content":"hi"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn chat_completions_openai_passthrough() {
    let env = test_env().await;
    let upstream = json!({
        "id": "chatcmpl_pass",
        "object": "chat.completion",
        "model": "gpt-4.1-mini",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "pong"},
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 2, "completion_tokens": 1, "total_tokens": 3}
    });
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(upstream.clone()))
        .mount(&env.openai_mock)
        .await;

    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", env.key))
                .body(Body::from(
                    r#"{"model":"gpt-4.1-mini","messages":[{"role":"user","content":"hi"}]}"#,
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
        Some("gpt-4.1-mini")
    );
    assert_eq!(
        response
            .headers()
            .get(&X_ROUTER_PROVIDER)
            .and_then(|v| v.to_str().ok()),
        Some("openai")
    );
    assert!(response.headers().get(&X_ROUTER_LATENCY_MS).is_some());
    let body = body_json(response).await;
    assert_eq!(body["choices"][0]["message"]["content"], "pong");
    assert_eq!(body["model"], "gpt-4.1-mini");
}

#[tokio::test]
async fn chat_completions_passthrough_persists_request_telemetry() {
    let env = test_env().await;
    let upstream = json!({
        "id": "chatcmpl_telem",
        "object": "chat.completion",
        "model": "gpt-4.1-mini",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "pong"},
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 2, "completion_tokens": 1, "total_tokens": 3}
    });
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(upstream))
        .mount(&env.openai_mock)
        .await;

    let response = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", env.key))
                .header(&X_SESSION_ID, "sess-passthrough-nonstream")
                .body(Body::from(
                    r#"{"model":"gpt-4.1-mini","messages":[{"role":"user","content":"hi"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let _ = body_json(response).await;

    tokio::task::yield_now().await;
    for _ in 0..20 {
        if !env.telemetry.records().await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let rows = env.telemetry.records().await;
    assert_eq!(
        rows.len(),
        1,
        "non-stream passthrough must persist request telemetry"
    );
    assert_eq!(rows[0].session_id, "sess-passthrough-nonstream");
    assert_eq!(rows[0].installation_id, env.installation_id);
    assert_eq!(rows[0].api_key_id, Some(env.api_key_id));
    assert_eq!(rows[0].provider, "openai");
    assert_eq!(rows[0].model, "gpt-4.1-mini");
    assert_eq!(rows[0].strategy, "stub");
    assert_eq!(rows[0].status_code, Some(200));
    assert_eq!(rows[0].span_type, "request");
    assert!(rows[0].route_latency_ms.is_some());
}

#[tokio::test]
async fn chat_completions_anthropic_translated() {
    let env = test_env().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "msg_translated",
            "type": "message",
            "role": "assistant",
            "model": "claude-haiku-4-5",
            "content": [{"type": "text", "text": "bonjour"}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 5, "output_tokens": 2}
        })))
        .mount(&env.anthropic_mock)
        .await;

    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", env.key))
                .body(Body::from(
                    r#"{"model":"claude-haiku-4-5","messages":[{"role":"user","content":"hi"}]}"#,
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
        Some("claude-haiku-4-5")
    );
    assert_eq!(
        response
            .headers()
            .get(&X_ROUTER_PROVIDER)
            .and_then(|v| v.to_str().ok()),
        Some("anthropic")
    );
    let body = body_json(response).await;
    assert_eq!(body["object"], "chat.completion");
    assert_eq!(body["choices"][0]["message"]["content"], "bonjour");
    assert_eq!(body["choices"][0]["finish_reason"], "stop");
}

#[tokio::test]
async fn messages_anthropic_passthrough() {
    let env = test_env().await;
    let upstream = json!({
        "id": "msg_pass",
        "type": "message",
        "role": "assistant",
        "model": "claude-haiku-4-5",
        "content": [{"type": "text", "text": "hello"}],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 1, "output_tokens": 1}
    });
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(upstream.clone()))
        .mount(&env.anthropic_mock)
        .await;

    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/messages")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", env.key))
                .body(Body::from(
                    r#"{"model":"claude-haiku-4-5","max_tokens":32,"messages":[{"role":"user","content":"hi"}]}"#,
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
        Some("claude-haiku-4-5")
    );
    assert_eq!(
        response
            .headers()
            .get(&X_ROUTER_PROVIDER)
            .and_then(|v| v.to_str().ok()),
        Some("anthropic")
    );
    let body = body_json(response).await;
    assert_eq!(body["content"][0]["text"], "hello");
    assert_eq!(body["type"], "message");
}

#[tokio::test]
async fn messages_openai_translated() {
    let env = test_env().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "chatcmpl_from_messages",
            "object": "chat.completion",
            "model": "gpt-4.1-mini",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "translated-hi"},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 3, "completion_tokens": 2, "total_tokens": 5}
        })))
        .mount(&env.openai_mock)
        .await;

    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/messages")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", env.key))
                .body(Body::from(
                    r#"{"model":"gpt-4.1-mini","max_tokens":32,"messages":[{"role":"user","content":"hi"}]}"#,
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
        Some("gpt-4.1-mini")
    );
    assert_eq!(
        response
            .headers()
            .get(&X_ROUTER_PROVIDER)
            .and_then(|v| v.to_str().ok()),
        Some("openai")
    );
    let body = body_json(response).await;
    assert_eq!(body["type"], "message");
    assert_eq!(body["role"], "assistant");
    assert_eq!(body["content"][0]["text"], "translated-hi");
    assert_eq!(body["stop_reason"], "end_turn");
}

#[tokio::test]
async fn chat_completions_stream_openai_passthrough() {
    let env = test_env().await;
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
        .mount(&env.openai_mock)
        .await;

    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", env.key))
                .body(Body::from(
                    r#"{"model":"gpt-4.1-mini","stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/event-stream")
    );
    assert_eq!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-cache")
    );
    assert_eq!(
        response
            .headers()
            .get(&X_ROUTER_PROVIDER)
            .and_then(|v| v.to_str().ok()),
        Some("openai")
    );
    assert!(response.headers().get(&X_ROUTER_LATENCY_MS).is_some());
    let body = body_text(response).await;
    assert!(body.contains("chat.completion.chunk"));
    assert!(body.contains("data: [DONE]"));
}

/// Regression for issue #42: passthrough SSE must persist usage exactly once.
#[tokio::test]
async fn passthrough_stream_persists_usage_telemetry_once() {
    let env = test_env().await;
    let sse = concat!(
        "data: {\"id\":\"chatcmpl_u\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4.1-mini\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}],\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":2,\"total_tokens\":11}}\n\n",
        "data: {\"id\":\"chatcmpl_u\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4.1-mini\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":2,\"total_tokens\":11}}\n\n",
        "data: [DONE]\n\n",
    );
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&env.openai_mock)
        .await;

    let response = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", env.key))
                .header(&X_SESSION_ID, "sess-passthrough-42")
                .body(Body::from(
                    r#"{"model":"gpt-4.1-mini","stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    // Drain the full SSE body so the stream reaches clean EOF and persists.
    let body = body_text(response).await;
    assert!(body.contains("data: [DONE]"));

    // Allow the spawned persist task to run.
    tokio::task::yield_now().await;
    for _ in 0..20 {
        if !env.telemetry.records().await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let rows = env.telemetry.records().await;
    assert_eq!(
        rows.len(),
        1,
        "passthrough SSE must persist usage exactly once (issue #42)"
    );
    assert_eq!(rows[0].session_id, "sess-passthrough-42");
    assert_eq!(rows[0].installation_id, env.installation_id);
    assert_eq!(rows[0].api_key_id, Some(env.api_key_id));
    assert_eq!(rows[0].provider, "openai");
    assert_eq!(rows[0].model, "gpt-4.1-mini");
    assert_eq!(rows[0].input_tokens, 9);
    assert_eq!(rows[0].output_tokens, 2);
    // gpt-4.1-mini @ openai: $0.40/$1.60 per 1M → 4 + 3 = 7 micros.
    assert_eq!(rows[0].cost_micros, 7);
    assert_eq!(rows[0].span_type, "request");
}

/// Translate-path streams must also persist usage once (issue #42).
#[tokio::test]
async fn translate_stream_persists_usage_telemetry_once() {
    let env = test_env().await;
    let sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_u\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-haiku-4-5\",\"content\":[],\"usage\":{\"input_tokens\":0,\"output_tokens\":0}}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"input_tokens\":5,\"output_tokens\":3}}\n\n",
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
        .mount(&env.anthropic_mock)
        .await;

    let response = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", env.key))
                .header(&X_SESSION_ID, "sess-translate-42")
                .body(Body::from(
                    r#"{"model":"claude-haiku-4-5","stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = body_text(response).await;
    assert!(body.contains("data: [DONE]") || body.contains("chat.completion.chunk"));

    tokio::task::yield_now().await;
    for _ in 0..20 {
        if !env.telemetry.records().await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let rows = env.telemetry.records().await;
    assert_eq!(
        rows.len(),
        1,
        "translate SSE must persist usage exactly once (issue #42)"
    );
    assert_eq!(rows[0].session_id, "sess-translate-42");
    assert_eq!(rows[0].provider, "anthropic");
    assert_eq!(rows[0].model, "claude-haiku-4-5");
    assert_eq!(rows[0].input_tokens, 5);
    assert_eq!(rows[0].output_tokens, 3);
    // claude-haiku-4-5 @ anthropic: $1/$5 per 1M → 5 + 15 = 20 micros.
    assert_eq!(rows[0].cost_micros, 20);
}

#[tokio::test]
async fn messages_stream_anthropic_passthrough() {
    let env = test_env().await;
    let sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_s\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-haiku-4-5\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}\n\n",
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
        .mount(&env.anthropic_mock)
        .await;

    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/messages")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", env.key))
                .body(Body::from(
                    r#"{"model":"claude-haiku-4-5","max_tokens":32,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/event-stream")
    );
    assert_eq!(
        response
            .headers()
            .get(&X_ROUTER_PROVIDER)
            .and_then(|v| v.to_str().ok()),
        Some("anthropic")
    );
    let body = body_text(response).await;
    assert!(body.contains("event: message_start"));
    assert!(body.contains("text_delta"));
    assert!(body.contains("event: message_stop"));
}

#[tokio::test]
async fn chat_completions_stream_anthropic_translated() {
    let env = test_env().await;
    let sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_x\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-haiku-4-5\",\"content\":[],\"usage\":{\"input_tokens\":2,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"cross\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"input_tokens\":2,\"output_tokens\":1}}\n\n",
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
        .mount(&env.anthropic_mock)
        .await;

    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", env.key))
                .body(Body::from(
                    r#"{"model":"claude-haiku-4-5","stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(&X_ROUTER_PROVIDER)
            .and_then(|v| v.to_str().ok()),
        Some("anthropic")
    );
    let body = body_text(response).await;
    assert!(body.contains("chat.completion.chunk"));
    assert!(body.contains("\"content\":\"cross\"") || body.contains("cross"));
    assert!(body.contains("data: [DONE]"));
}

#[tokio::test]
async fn messages_stream_openai_translated() {
    let env = test_env().await;
    let sse = concat!(
        "data: {\"id\":\"chatcmpl_m\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4.1-mini\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl_m\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4.1-mini\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hey\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl_m\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4.1-mini\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1,\"total_tokens\":2}}\n\n",
        "data: [DONE]\n\n",
    );
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&env.openai_mock)
        .await;

    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/messages")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", env.key))
                .body(Body::from(
                    r#"{"model":"gpt-4.1-mini","max_tokens":32,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(&X_ROUTER_PROVIDER)
            .and_then(|v| v.to_str().ok()),
        Some("openai")
    );
    let body = body_text(response).await;
    assert!(body.contains("event: message_start"));
    assert!(body.contains("content_block_delta"));
    assert!(body.contains("event: message_stop"));
}

#[test]
fn byok_from_headers_trims_and_rejects_blank() {
    let mut headers = HeaderMap::new();
    assert_eq!(byok_from_headers(&headers), None);

    headers.insert(X_ROUTER_BYOK_KEY, HeaderValue::from_static("   "));
    assert_eq!(byok_from_headers(&headers), None);

    headers.insert(X_ROUTER_BYOK_KEY, HeaderValue::from_static(""));
    assert_eq!(byok_from_headers(&headers), None);

    headers.insert(X_ROUTER_BYOK_KEY, HeaderValue::from_static("  sk-live  "));
    assert_eq!(byok_from_headers(&headers), Some("sk-live"));
}

/// Kill `==`→`!=` in `estimate_stream_cost_micros` provider match.
///
/// Happy-path SSE cost asserts are not enough: concentrate bindings share the
/// same USD rates as the primary provider, so `!=` can still pick a same-priced
/// sibling. An unbound provider must yield zero (not "any other binding").
#[test]
fn estimate_stream_cost_micros_requires_exact_provider_match() {
    let usage = router_sse::StreamUsage {
        input_tokens: 9,
        output_tokens: 2,
        cached_tokens: 0,
    };
    // gpt-4.1-mini @ openai: $0.40/$1.60 per 1M → 4 + 3 = 7 micros.
    assert_eq!(
        estimate_stream_cost_micros("gpt-4.1-mini", "openai", &usage),
        7
    );
    // Unbound provider: must be 0. With `==` flipped to `!=`, find would return
    // openai/concentrate and produce a non-zero cost.
    assert_eq!(
        estimate_stream_cost_micros("gpt-4.1-mini", "anthropic", &usage),
        0
    );
    assert_eq!(
        estimate_stream_cost_micros("no-such-model", "openai", &usage),
        0
    );
}

#[tokio::test]
async fn deep_nesting_and_duplicate_keys_return_400_without_upstream() {
    let env = test_env().await;
    // Upstream must not be contacted for rejected bodies.
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&env.openai_mock)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&env.anthropic_mock)
        .await;

    let deep = format!(
        r#"{{"model":"gpt-4.1-mini","a":{}1{}}}"#,
        "[".repeat(300),
        "]".repeat(300)
    );
    let cases = [
        ("deep nesting", deep.as_str()),
        (
            "plain duplicate model",
            r#"{"model":"gpt-4.1-mini","model":"gpt-5.4","messages":[{"role":"user","content":"hi"}]}"#,
        ),
        (
            "escaped duplicate model",
            r#"{"model":"gpt-4.1-mini","\u006dodel":"gpt-5.4","messages":[{"role":"user","content":"hi"}]}"#,
        ),
    ];

    for (name, body) in cases {
        let response = env
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/chat/completions")
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {}", env.key))
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "chat {name} should be 400"
        );

        let response = env
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {}", env.key))
                    .body(Body::from(
                        body.replace("gpt-4.1-mini", "claude-haiku-4-5")
                            .replace("gpt-5.4", "claude-opus-4-6"),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "messages {name} should be 400"
        );
    }
}

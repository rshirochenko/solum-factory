use super::*;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Request, StatusCode};
use http_body_util::BodyExt;
use router_auth::MemoryAuthStore;
use router_providers::{AnthropicClient, OpenAiClient, ProviderRegistry};
use tower::ServiceExt;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::health::AppState;
use crate::route::RouteServices;
use crate::router::app_router;
use router_serving::AttemptError;
use router_translate::OpenAiUsage;
use serde_json::{json, Value};

#[test]
fn responses_failover_flag_boundaries() {
    assert!(!responses_failover_flag(0, false));
    assert!(!responses_failover_flag(1, false));
    assert!(responses_failover_flag(2, false));
    assert!(responses_failover_flag(1, true));
    assert!(responses_failover_flag(0, true));
    assert!(responses_failover_flag(3, true));
}

struct TestEnv {
    app: axum::Router,
    key: String,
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
    let key = store
        .issue_routing_key(Uuid::nil(), "__test__", "Test")
        .unwrap();
    let state = AppState {
        auth: Some(store),
        db: None,
        routing: RouteServices::default(),
        providers,
        telemetry: None,
        analytics: Arc::new(router_analytics::NoopEmitter),
        excluded_providers: Default::default(),
        gateway_providers: Default::default(),
    };

    TestEnv {
        app: app_router(state),
        key,
        openai_mock,
        anthropic_mock,
    }
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).expect("json")
}

#[tokio::test]
async fn responses_requires_rk_key() {
    let env = test_env().await;
    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/responses")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"model":"auto","input":"hi"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn responses_success_returns_openai_shaped_body() {
    let env = test_env().await;
    // Default stub routes to anthropic claude-haiku-4-5.
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "msg_resp",
            "type": "message",
            "role": "assistant",
            "model": "claude-haiku-4-5",
            "content": [{"type": "text", "text": "hello-responses"}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 3, "output_tokens": 2}
        })))
        .mount(&env.anthropic_mock)
        .await;

    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/responses")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", env.key))
                .body(Body::from(
                    r#"{"model":"auto","input":"hi","instructions":"be brief"}"#,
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
    assert_eq!(
        response
            .headers()
            .get(&X_ROUTER_FAILOVER_ATTEMPTS)
            .and_then(|v| v.to_str().ok()),
        Some("1")
    );

    let body = body_json(response).await;
    assert_eq!(body["object"], "response");
    assert_eq!(body["status"], "completed");
    assert_eq!(body["model"], "claude-haiku-4-5");
    assert_eq!(body["output"][0]["type"], "message");
    assert_eq!(body["output"][0]["role"], "assistant");
    assert_eq!(body["output"][0]["content"][0]["type"], "output_text");
    assert_eq!(body["output"][0]["content"][0]["text"], "hello-responses");
    assert_eq!(body["usage"]["input_tokens"], 3);
    assert_eq!(body["usage"]["output_tokens"], 2);
}

#[tokio::test]
async fn responses_failover_on_primary_503() {
    let env = test_env().await;

    // Primary (anthropic baseline) fails once with 503 / 529-class error.
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(503).set_body_string("overloaded"))
        .mount(&env.anthropic_mock)
        .await;

    // First different-provider fallback is an OpenAI catalog model.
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
        .mount(&env.openai_mock)
        .await;

    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/responses")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", env.key))
                .body(Body::from(r#"{"model":"auto","input":"hi"}"#))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(&X_ROUTER_FAILOVER_ATTEMPTS)
            .and_then(|v| v.to_str().ok()),
        Some("2")
    );
    assert_eq!(
        response
            .headers()
            .get(&X_ROUTER_PROVIDER)
            .and_then(|v| v.to_str().ok()),
        Some("openai")
    );
    let body = body_json(response).await;
    assert_eq!(body["object"], "response");
    assert_eq!(body["output"][0]["content"][0]["text"], "failover-ok");
    assert_eq!(body["status"], "completed");
}

#[tokio::test]
async fn responses_rejects_empty_buffered_completion_before_settlement() {
    let env = test_env().await;

    // Primary anthropic returns an empty assistant turn (null/empty text).
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "msg_empty",
            "type": "message",
            "role": "assistant",
            "model": "claude-haiku-4-5",
            "content": [],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 3, "output_tokens": 0}
        })))
        .mount(&env.anthropic_mock)
        .await;

    // Failover to OpenAI with a healthy completion (mirrors upstream debit test).
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "chatcmpl_after_empty",
            "object": "chat.completion",
            "model": "gpt-4.1-nano",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "recovered"},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 2, "completion_tokens": 1, "total_tokens": 3}
        })))
        .mount(&env.openai_mock)
        .await;

    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/responses")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", env.key))
                .body(Body::from(r#"{"model":"auto","input":"Summarize"}"#))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(&X_ROUTER_FAILOVER_ATTEMPTS)
            .and_then(|v| v.to_str().ok()),
        Some("2")
    );
    assert_eq!(
        response
            .headers()
            .get(&X_ROUTER_PROVIDER)
            .and_then(|v| v.to_str().ok()),
        Some("openai")
    );
    let body = body_json(response).await;
    assert_eq!(body["status"], "completed");
    assert_eq!(body["output"][0]["content"][0]["text"], "recovered");
}

#[tokio::test]
async fn responses_empty_openai_completion_does_not_settle_as_completed() {
    let env = test_env().await;

    // Force OpenAI primary via strategy isn't available here; stub anthropic
    // empty then OpenAI empty so failover exhausts without a completed body.
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "msg_empty",
            "type": "message",
            "role": "assistant",
            "model": "claude-haiku-4-5",
            "content": [],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 1, "output_tokens": 0}
        })))
        .mount(&env.anthropic_mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "chatcmpl_empty",
            "object": "chat.completion",
            "model": "gpt-4.1-nano",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": null},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 1, "completion_tokens": 0, "total_tokens": 1}
        })))
        .mount(&env.openai_mock)
        .await;

    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/responses")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", env.key))
                .body(Body::from(r#"{"model":"auto","input":"Summarize"}"#))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_ne!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_ne!(
        body.get("status").and_then(|s| s.as_str()),
        Some("completed")
    );
    assert!(
        body["error"].as_str().is_some() || body.get("message").is_some(),
        "empty completions must surface a failover/error envelope, got {body}"
    );
}

#[tokio::test]
async fn previous_response_id_stays_on_native_openai() {
    let env = test_env().await;

    Mock::given(method("POST"))
        .and(path("/v1/responses"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "resp_next",
            "object": "response",
            "status": "completed",
            "model": "gpt-4.1-nano",
            "output": [{
                "type": "message",
                "id": "msg_1",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "Tests added"}],
                "status": "completed"
            }],
            "usage": {"input_tokens": 5, "output_tokens": 2, "total_tokens": 7}
        })))
        .mount(&env.openai_mock)
        .await;

    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/responses")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", env.key))
                .body(Body::from(
                    r#"{"model":"gpt-4.1-nano","previous_response_id":"resp_prior","input":"now add tests"}"#,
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
    let body = body_json(response).await;
    assert_eq!(body["id"], "resp_next");
    assert_eq!(body["status"], "completed");
    assert_eq!(body["output"][0]["content"][0]["text"], "Tests added");
}

#[test]
fn filter_plan_openai_only_rejects_translated_only_plans() {
    use router_core::Decision;
    use router_serving::FailoverPlan;

    let anthropic = Decision::new("anthropic", "claude-haiku-4-5", "test");
    let plan = FailoverPlan::new(anthropic);
    assert!(
        filter_plan_openai_only(plan).is_none(),
        "translated-only plans must be unavailable for previous_response_id"
    );

    let openai = Decision::new("openai", "gpt-4.1-nano", "test");
    let mixed = FailoverPlan::new(Decision::new("anthropic", "claude-haiku-4-5", "test"))
        .with_fallbacks(vec![openai]);
    let filtered = filter_plan_openai_only(mixed).expect("openai fallback");
    assert_eq!(filtered.primary.provider.as_str(), "openai");
    assert_eq!(filtered.primary.model.as_str(), "gpt-4.1-nano");
}

#[test]
fn filter_plan_openai_only_dedupes_primary_and_keeps_other_openai() {
    use router_core::Decision;
    use router_serving::FailoverPlan;

    // Primary openai + same-model duplicate + different openai + anthropic.
    // Kills &&/||/!= mutants on the fallback filter (line that drops primary dupes).
    let primary = Decision::new("openai", "gpt-4.1-nano", "primary");
    let same = Decision::new("openai", "gpt-4.1-nano", "dupe");
    let other = Decision::new("openai", "gpt-4.1-mini", "other");
    let anthropic = Decision::new("anthropic", "claude-haiku-4-5", "skip");
    let plan = FailoverPlan::new(primary)
        .with_fallbacks(vec![same, other, anthropic])
        .with_rescue(Some(Decision::new("openai", "gpt-4.1-mini", "rescue")));
    let filtered = filter_plan_openai_only(plan).expect("openai plan");
    assert_eq!(filtered.primary.model.as_str(), "gpt-4.1-nano");
    assert_eq!(filtered.fallbacks.len(), 1);
    assert_eq!(filtered.fallbacks[0].model.as_str(), "gpt-4.1-mini");
    assert!(filtered
        .fallbacks
        .iter()
        .all(|d| d.provider.as_str() == "openai"));
    assert_eq!(
        filtered.rescue.as_ref().map(|d| d.model.as_str()),
        Some("gpt-4.1-mini")
    );
}

#[test]
fn completion_from_openai_chat_content_filter_incomplete() {
    use router_translate::{OpenAiChatMessage, OpenAiChatResponse, OpenAiChoice};

    let chat = OpenAiChatResponse {
        id: "c".into(),
        object: "chat.completion".into(),
        created: None,
        model: "m".into(),
        choices: vec![OpenAiChoice {
            index: 0,
            message: OpenAiChatMessage {
                role: "assistant".into(),
                content: Some(router_translate::OpenAiMessageContent::Text(
                    "answer".into(),
                )),
                tool_calls: None,
                tool_call_id: None,
                name: None,
                reasoning_content: None,
            },
            finish_reason: Some("content_filter".into()),
        }],
        usage: None,
    };
    let completion = completion_from_openai_chat(chat);
    assert_eq!(
        completion.incomplete_reason.as_deref(),
        Some("content_filter")
    );
    let body = build_responses_body(completion, "gpt-test", None);
    assert_eq!(body.status, "incomplete");
    assert_eq!(
        body.incomplete_details.as_ref().map(|d| d.reason.as_str()),
        Some("content_filter")
    );
}

#[test]
fn build_responses_body_length_cap_skips_empty_message_keeps_reasoning() {
    let body = build_responses_body(
        UpstreamCompletion {
            text: String::new(),
            usage: Some(ResponsesUsage {
                input_tokens: 12,
                output_tokens: 7,
                total_tokens: 19,
            }),
            incomplete_reason: Some("max_output_tokens".into()),
            reasoning: Some("  thinking  ".into()),
            native_body: None,
        },
        "gpt-test",
        None,
    );
    assert_eq!(body.status, "incomplete");
    assert_eq!(
        body.incomplete_details.as_ref().map(|d| d.reason.as_str()),
        Some("max_output_tokens")
    );
    assert_eq!(body.output.len(), 1);
    assert_eq!(body.output[0].item_type, "reasoning");
    assert_eq!(body.output[0].content[0].text, "thinking");
    // Empty incomplete must not invent a blank message item (kills !text / || mutants).
    assert!(!body.output.iter().any(|o| o.item_type == "message"));
}

#[test]
fn build_responses_body_completed_always_emits_message() {
    let body = build_responses_body(
        UpstreamCompletion {
            text: String::new(),
            usage: None,
            incomplete_reason: None,
            reasoning: Some("".into()),
            native_body: None,
        },
        "gpt-test",
        None,
    );
    assert_eq!(body.status, "completed");
    assert!(body.incomplete_details.is_none());
    // Empty reasoning filtered out; completed still gets a message shell.
    assert_eq!(body.output.len(), 1);
    assert_eq!(body.output[0].item_type, "message");
}

#[test]
fn native_responses_request_body_preserves_previous_id_and_skips_blank() {
    let with_prev = ResponsesRequest {
        model: Some("gpt-4.1-nano".into()),
        input: ResponsesInput::Text("now add tests".into()),
        instructions: Some("be brief".into()),
        max_output_tokens: Some(32),
        tools: None,
        metadata: Some(json!({"k": "v"})),
        previous_response_id: Some("  resp_prior  ".into()),
        strategy: None,
        rescue_model: None,
    };
    let value = native_responses_request_body(&with_prev, "gpt-4.1-nano");
    assert_eq!(value["model"], "gpt-4.1-nano");
    assert_eq!(value["input"], "now add tests");
    assert_eq!(value["previous_response_id"], "resp_prior");
    assert_eq!(value["stream"], false);
    assert_eq!(value["instructions"], "be brief");
    assert_eq!(value["max_output_tokens"], 32);

    let blank = ResponsesRequest {
        previous_response_id: Some("   ".into()),
        ..with_prev.clone()
    };
    let value = native_responses_request_body(&blank, "gpt-4.1-nano");
    assert!(
        value.get("previous_response_id").is_none(),
        "whitespace-only previous_response_id must be omitted"
    );
}

#[test]
fn extract_openai_reasoning_filters_empty() {
    use router_translate::{OpenAiChatMessage, OpenAiChatResponse, OpenAiChoice};

    let with = OpenAiChatResponse {
        id: "c".into(),
        object: "chat.completion".into(),
        created: None,
        model: "m".into(),
        choices: vec![OpenAiChoice {
            index: 0,
            message: OpenAiChatMessage {
                role: "assistant".into(),
                content: None,
                tool_calls: None,
                tool_call_id: None,
                name: None,
                reasoning_content: Some("think".into()),
            },
            finish_reason: Some("length".into()),
        }],
        usage: None,
    };
    assert_eq!(extract_openai_reasoning(&with).as_deref(), Some("think"));

    let empty = OpenAiChatResponse {
        choices: vec![OpenAiChoice {
            message: OpenAiChatMessage {
                reasoning_content: Some(String::new()),
                ..with.choices[0].message.clone()
            },
            ..with.choices[0].clone()
        }],
        ..with.clone()
    };
    assert!(extract_openai_reasoning(&empty).is_none());

    let missing = OpenAiChatResponse {
        choices: vec![OpenAiChoice {
            message: OpenAiChatMessage {
                reasoning_content: None,
                ..with.choices[0].message.clone()
            },
            ..with.choices[0].clone()
        }],
        ..with
    };
    assert!(extract_openai_reasoning(&missing).is_none());
}

#[tokio::test]
async fn length_capped_reasoning_settles_incomplete_once() {
    let env = test_env().await;

    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "msg_cap",
            "type": "message",
            "role": "assistant",
            "model": "claude-haiku-4-5",
            "content": [{"type": "thinking", "thinking": "thinking"}],
            "stop_reason": "max_tokens",
            "usage": {"input_tokens": 12, "output_tokens": 7}
        })))
        .mount(&env.anthropic_mock)
        .await;

    let response = env
        .app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/responses")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", env.key))
                .body(Body::from(r#"{"model":"auto","input":"think hard"}"#))
                .unwrap(),
        )
        .await
        .unwrap();

    // Anthropic max_tokens maps to finish_reason length via translation; settle once.
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(&X_ROUTER_FAILOVER_ATTEMPTS)
            .and_then(|v| v.to_str().ok()),
        Some("1")
    );
    let body = body_json(response).await;
    assert_eq!(body["status"], "incomplete");
    assert_eq!(body["incomplete_details"]["reason"], "max_output_tokens");
    assert_eq!(body["usage"]["output_tokens"], 7);
}

#[test]
fn byok_from_headers_trims_and_rejects_blank() {
    let mut headers = HeaderMap::new();
    assert_eq!(byok_from_headers(&headers), None);

    headers.insert(X_ROUTER_BYOK_KEY, HeaderValue::from_static("   "));
    assert_eq!(byok_from_headers(&headers), None);

    headers.insert(X_ROUTER_BYOK_KEY, HeaderValue::from_static(" sk-byok "));
    assert_eq!(byok_from_headers(&headers), Some("sk-byok"));
}

#[test]
fn usage_from_openai_prefers_nonzero_total_else_sums() {
    let summed = usage_from_openai(OpenAiUsage {
        prompt_tokens: 3,
        completion_tokens: 4,
        total_tokens: 0,
        ..OpenAiUsage::default()
    });
    assert_eq!(summed.input_tokens, 3);
    assert_eq!(summed.output_tokens, 4);
    assert_eq!(summed.total_tokens, 7);

    let explicit = usage_from_openai(OpenAiUsage {
        prompt_tokens: 3,
        completion_tokens: 4,
        total_tokens: 99,
        ..OpenAiUsage::default()
    });
    assert_eq!(explicit.total_tokens, 99);
}

#[test]
fn status_from_attempt_maps_timeout_and_network() {
    assert_eq!(
        status_from_attempt(&AttemptError::Timeout),
        Some(StatusCode::GATEWAY_TIMEOUT)
    );
    assert_eq!(
        status_from_attempt(&AttemptError::Network("reset".into())),
        Some(StatusCode::BAD_GATEWAY)
    );
    assert_eq!(
        status_from_attempt(&AttemptError::from_status(429, "slow")),
        Some(StatusCode::TOO_MANY_REQUESTS)
    );
    assert_eq!(status_from_attempt(&AttemptError::Other("x".into())), None);
}

#[test]
fn responses_to_chat_request_rejects_empty_and_drops_empty_tools() {
    // System-only Items → BadRequest (empty non-system messages guard).
    let system_only = ResponsesRequest {
        model: Some("auto".into()),
        input: ResponsesInput::Items(vec![json!({"role":"system","content":"sys"})]),
        instructions: None,
        max_output_tokens: None,
        tools: Some(vec![json!({"not":"a-tool"})]),
        metadata: None,
        previous_response_id: None,
        strategy: None,
        rescue_model: None,
    };
    assert!(matches!(
        responses_to_chat_request(&system_only),
        Err(ResponsesError::BadRequest(_))
    ));

    // Empty Items → BadRequest (messages.is_empty guard).
    let no_items = ResponsesRequest {
        model: None,
        input: ResponsesInput::Items(vec![]),
        instructions: None,
        max_output_tokens: None,
        tools: None,
        metadata: None,
        previous_response_id: None,
        strategy: None,
        rescue_model: None,
    };
    assert!(matches!(
        responses_to_chat_request(&no_items),
        Err(ResponsesError::BadRequest(_))
    ));

    // Whitespace instructions skipped; unparseable tools filter to None.
    let with_user = ResponsesRequest {
        model: Some("auto".into()),
        input: ResponsesInput::Text("hi".into()),
        instructions: Some("  ".into()),
        max_output_tokens: Some(16),
        tools: Some(vec![json!({"not":"a-tool"})]),
        metadata: None,
        previous_response_id: None,
        strategy: None,
        rescue_model: None,
    };
    let chat = responses_to_chat_request(&with_user).expect("user text");
    assert_eq!(chat.messages.len(), 1);
    assert!(
        chat.tools.is_none(),
        "unparseable tools must filter to None"
    );
    assert_eq!(chat.max_tokens, Some(16));
}

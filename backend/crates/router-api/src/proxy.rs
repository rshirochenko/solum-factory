//! Inference proxy: `/v1/chat/completions` + `/v1/messages` (stream + non-stream).

use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, header::HeaderName, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bytes::Bytes;
use futures_util::stream::{Stream, StreamExt};
use router_auth::AuthContext;
use router_providers::{ProviderByteStream, ProviderError};
use router_sse::{
    map_upstream_stream, with_idle_timeout, AnthropicToOpenAiSse, OpenAiToAnthropicSse,
    PassthroughForwarder, SseError, DEFAULT_SSE_IDLE_TIMEOUT,
};
use router_translate::{
    anthropic_to_openai_request, anthropic_to_openai_response, openai_to_anthropic_request,
    openai_to_anthropic_response, AnthropicMessagesRequest, AnthropicMessagesResponse,
    AnthropicToOpenAiOptions, OpenAiChatRequest, OpenAiChatResponse, OpenAiToAnthropicOptions,
    TranslateError,
};
use serde_json::{json, Value};

use crate::health::AppState;
use crate::route::{
    build_domain_request, resolve_strategy_name, select_strategy, RouteApiError, RouteHttpRequest,
    X_ROUTER_MODEL, X_ROUTER_STRATEGY,
};

/// Response header carrying the selected upstream provider.
pub const X_ROUTER_PROVIDER: HeaderName = HeaderName::from_static("x-router-provider");

/// Response header carrying end-to-end proxy latency in milliseconds.
pub const X_ROUTER_LATENCY_MS: HeaderName = HeaderName::from_static("x-router-latency-ms");

/// Optional BYOK override header (raw upstream API key).
pub const X_ROUTER_BYOK_KEY: HeaderName = HeaderName::from_static("x-router-byok-key");

/// `POST /v1/chat/completions` — OpenAI-compatible proxy (stream + non-stream).
pub async fn chat_completions(
    _auth: AuthContext,
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<OpenAiChatRequest>,
) -> Result<Response, ProxyError> {
    let started = Instant::now();
    let route_body = route_fields_from_openai(&body);
    let strategy_name =
        resolve_strategy_name(&route_body, &headers, &state.routing.default_strategy);
    let domain_req = build_domain_request(&route_body, state.routing.route_ctx.catalog.as_ref());
    let strategy = select_strategy(&state.routing, &strategy_name)?;
    let decision = strategy
        .route(&state.routing.route_ctx, domain_req)
        .await
        .map_err(ProxyError::from)?;

    let byok = byok_from_headers(&headers);
    let client_model = body.model.clone();
    let streaming = body.stream == Some(true);

    if streaming {
        let latency_ms = started.elapsed().as_millis() as u64;
        return stream_chat_completions(
            &state,
            body,
            &decision.model,
            &decision.provider,
            &strategy_name,
            client_model.as_deref(),
            byok,
            latency_ms,
        )
        .await;
    }

    let response_json = match decision.provider.as_str() {
        "openai" => {
            let mut upstream = body.clone();
            upstream.model = Some(decision.model.clone());
            upstream.stream = Some(false);
            let upstream_resp = state
                .providers
                .complete_chat("openai", &upstream, byok)
                .await
                .map_err(ProxyError::from)?;
            upstream_resp
                .body_value()
                .map_err(|err| ProxyError::BadGateway(err.to_string()))?
        }
        "anthropic" => {
            let translated = openai_to_anthropic_request(
                &body,
                &OpenAiToAnthropicOptions {
                    target_model: Some(decision.model.clone()),
                },
            )
            .map_err(ProxyError::from)?;
            let mut translated = translated;
            if translated.max_tokens.is_none() {
                translated.max_tokens = Some(4096);
            }
            translated.stream = Some(false);
            let upstream_resp = state
                .providers
                .complete_messages("anthropic", &translated, byok)
                .await
                .map_err(ProxyError::from)?;
            let anthropic: AnthropicMessagesResponse = upstream_resp
                .body_json()
                .map_err(|err| ProxyError::BadGateway(err.to_string()))?;
            let openai = anthropic_to_openai_response(&anthropic, client_model.as_deref())
                .map_err(ProxyError::from)?;
            serde_json::to_value(openai).map_err(|err| ProxyError::BadGateway(err.to_string()))?
        }
        other => {
            return Err(ProxyError::BadGateway(format!(
                "unsupported provider '{other}' for chat completions"
            )))
        }
    };

    Ok(proxy_success(
        response_json,
        &decision.model,
        &decision.provider,
        &strategy_name,
        started.elapsed().as_millis() as u64,
    )
    .into_response())
}

/// `POST /v1/messages` — Anthropic-compatible proxy (stream + non-stream).
pub async fn messages(
    _auth: AuthContext,
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<AnthropicMessagesRequest>,
) -> Result<Response, ProxyError> {
    let started = Instant::now();
    let route_body = route_fields_from_anthropic(&body);
    let strategy_name =
        resolve_strategy_name(&route_body, &headers, &state.routing.default_strategy);
    let domain_req = build_domain_request(&route_body, state.routing.route_ctx.catalog.as_ref());
    let strategy = select_strategy(&state.routing, &strategy_name)?;
    let decision = strategy
        .route(&state.routing.route_ctx, domain_req)
        .await
        .map_err(ProxyError::from)?;

    let byok = byok_from_headers(&headers);
    let client_model = body.model.clone();
    let streaming = body.stream == Some(true);

    if streaming {
        let latency_ms = started.elapsed().as_millis() as u64;
        return stream_messages(
            &state,
            body,
            &decision.model,
            &decision.provider,
            &strategy_name,
            client_model.as_deref(),
            byok,
            latency_ms,
        )
        .await;
    }

    let response_json = match decision.provider.as_str() {
        "anthropic" => {
            let mut upstream = body.clone();
            upstream.model = Some(decision.model.clone());
            if upstream.max_tokens.is_none() {
                upstream.max_tokens = Some(4096);
            }
            upstream.stream = Some(false);
            let upstream_resp = state
                .providers
                .complete_messages("anthropic", &upstream, byok)
                .await
                .map_err(ProxyError::from)?;
            upstream_resp
                .body_value()
                .map_err(|err| ProxyError::BadGateway(err.to_string()))?
        }
        "openai" => {
            let translated = anthropic_to_openai_request(
                &body,
                &AnthropicToOpenAiOptions {
                    target_model: Some(decision.model.clone()),
                    strict_tools: false,
                },
            )
            .map_err(ProxyError::from)?;
            let mut translated = translated;
            translated.stream = Some(false);
            let upstream_resp = state
                .providers
                .complete_chat("openai", &translated, byok)
                .await
                .map_err(ProxyError::from)?;
            let openai: OpenAiChatResponse = upstream_resp
                .body_json()
                .map_err(|err| ProxyError::BadGateway(err.to_string()))?;
            let anthropic = openai_to_anthropic_response(&openai, client_model.as_deref())
                .map_err(ProxyError::from)?;
            serde_json::to_value(anthropic)
                .map_err(|err| ProxyError::BadGateway(err.to_string()))?
        }
        other => {
            return Err(ProxyError::BadGateway(format!(
                "unsupported provider '{other}' for messages"
            )))
        }
    };

    Ok(proxy_success(
        response_json,
        &decision.model,
        &decision.provider,
        &strategy_name,
        started.elapsed().as_millis() as u64,
    )
    .into_response())
}

#[allow(clippy::too_many_arguments)]
async fn stream_chat_completions(
    state: &AppState,
    body: OpenAiChatRequest,
    model: &str,
    provider: &str,
    strategy: &str,
    client_model: Option<&str>,
    byok: Option<&str>,
    latency_ms: u64,
) -> Result<Response, ProxyError> {
    let idle = DEFAULT_SSE_IDLE_TIMEOUT;
    match provider {
        "openai" => {
            let mut upstream_req = body;
            upstream_req.model = Some(model.to_string());
            upstream_req.stream = Some(true);
            let upstream = state
                .providers
                .stream_chat("openai", &upstream_req, byok)
                .await
                .map_err(ProxyError::from)?;
            Ok(sse_response(
                model,
                provider,
                strategy,
                latency_ms,
                passthrough_byte_stream(upstream, idle),
            ))
        }
        "anthropic" => {
            let translated = openai_to_anthropic_request(
                &body,
                &OpenAiToAnthropicOptions {
                    target_model: Some(model.to_string()),
                },
            )
            .map_err(ProxyError::from)?;
            let mut translated = translated;
            if translated.max_tokens.is_none() {
                translated.max_tokens = Some(4096);
            }
            translated.stream = Some(true);
            let upstream = state
                .providers
                .stream_messages("anthropic", &translated, byok)
                .await
                .map_err(ProxyError::from)?;
            let translator = Arc::new(Mutex::new(AnthropicToOpenAiSse::new().with_hints(
                format!("chatcmpl_{}", model.replace(['/', '.'], "_")),
                client_model.unwrap_or(model).to_string(),
                chrono_now(),
            )));
            let push_t = Arc::clone(&translator);
            let finish_t = Arc::clone(&translator);
            Ok(sse_response(
                model,
                provider,
                strategy,
                latency_ms,
                translate_byte_stream(
                    upstream,
                    idle,
                    move |chunk| {
                        push_t
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .push(chunk)
                    },
                    move || {
                        finish_t
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .finish()
                    },
                ),
            ))
        }
        other => Err(ProxyError::BadGateway(format!(
            "unsupported provider '{other}' for streaming chat completions"
        ))),
    }
}

#[allow(clippy::too_many_arguments)]
async fn stream_messages(
    state: &AppState,
    body: AnthropicMessagesRequest,
    model: &str,
    provider: &str,
    strategy: &str,
    client_model: Option<&str>,
    byok: Option<&str>,
    latency_ms: u64,
) -> Result<Response, ProxyError> {
    let idle = DEFAULT_SSE_IDLE_TIMEOUT;
    match provider {
        "anthropic" => {
            let mut upstream_req = body;
            upstream_req.model = Some(model.to_string());
            if upstream_req.max_tokens.is_none() {
                upstream_req.max_tokens = Some(4096);
            }
            upstream_req.stream = Some(true);
            let upstream = state
                .providers
                .stream_messages("anthropic", &upstream_req, byok)
                .await
                .map_err(ProxyError::from)?;
            Ok(sse_response(
                model,
                provider,
                strategy,
                latency_ms,
                passthrough_byte_stream(upstream, idle),
            ))
        }
        "openai" => {
            let translated = anthropic_to_openai_request(
                &body,
                &AnthropicToOpenAiOptions {
                    target_model: Some(model.to_string()),
                    strict_tools: false,
                },
            )
            .map_err(ProxyError::from)?;
            let mut translated = translated;
            translated.stream = Some(true);
            let upstream = state
                .providers
                .stream_chat("openai", &translated, byok)
                .await
                .map_err(ProxyError::from)?;
            let translator = Arc::new(Mutex::new(OpenAiToAnthropicSse::new().with_hints(
                format!("msg_{}", model.replace(['/', '.'], "_")),
                client_model.unwrap_or(model),
            )));
            let push_t = Arc::clone(&translator);
            let finish_t = Arc::clone(&translator);
            Ok(sse_response(
                model,
                provider,
                strategy,
                latency_ms,
                translate_byte_stream(
                    upstream,
                    idle,
                    move |chunk| {
                        push_t
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .push(chunk)
                    },
                    move || {
                        finish_t
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .finish()
                    },
                ),
            ))
        }
        other => Err(ProxyError::BadGateway(format!(
            "unsupported provider '{other}' for streaming messages"
        ))),
    }
}

fn passthrough_byte_stream(
    upstream: ProviderByteStream,
    idle: Duration,
) -> impl Stream<Item = Result<Bytes, Infallible>> + Send {
    let timed = with_idle_timeout(upstream, idle);
    let mut forwarder = PassthroughForwarder::new();
    timed.map(move |item| {
        let out = match item {
            Ok(bytes) => match forwarder.observe(bytes) {
                Ok(b) => b,
                Err(err) => Bytes::from(sse_error_frame(&err)),
            },
            Err(err) => Bytes::from(sse_error_frame(&err)),
        };
        Ok::<Bytes, Infallible>(out)
    })
}

fn translate_byte_stream<P, F>(
    upstream: ProviderByteStream,
    idle: Duration,
    push: P,
    finish: F,
) -> impl Stream<Item = Result<Bytes, Infallible>> + Send
where
    P: FnMut(&[u8]) -> Result<Vec<Bytes>, SseError> + Send + 'static,
    F: FnMut() -> Result<Vec<Bytes>, SseError> + Send + 'static,
{
    map_upstream_stream(upstream, idle, push, finish).map(|item| {
        let out = match item {
            Ok(bytes) => bytes,
            Err(err) => Bytes::from(sse_error_frame(&err)),
        };
        Ok::<Bytes, Infallible>(out)
    })
}

fn sse_error_frame(err: &SseError) -> Vec<u8> {
    // Post-commit errors as SSE comment frames (no panic / no JSON 500 mid-stream).
    format!(": router-sse-error {err}\n\n").into_bytes()
}

fn sse_response<S>(
    model: &str,
    provider: &str,
    strategy: &str,
    latency_ms: u64,
    stream: S,
) -> Response
where
    S: Stream<Item = Result<Bytes, Infallible>> + Send + 'static,
{
    let mut response = Response::new(Body::from_stream(stream));
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert(header::CONNECTION, HeaderValue::from_static("keep-alive"));
    if let Ok(value) = HeaderValue::from_str(model) {
        headers.insert(X_ROUTER_MODEL, value);
    }
    if let Ok(value) = HeaderValue::from_str(provider) {
        headers.insert(X_ROUTER_PROVIDER, value);
    }
    if let Ok(value) = HeaderValue::from_str(&latency_ms.to_string()) {
        headers.insert(X_ROUTER_LATENCY_MS, value);
    }
    if let Ok(value) = HeaderValue::from_str(strategy) {
        headers.insert(X_ROUTER_STRATEGY, value);
    }
    response
}

fn chrono_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn proxy_success(
    body: Value,
    model: &str,
    provider: &str,
    strategy: &str,
    latency_ms: u64,
) -> impl IntoResponse {
    let mut header_map = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(model) {
        header_map.insert(X_ROUTER_MODEL, value);
    }
    if let Ok(value) = HeaderValue::from_str(provider) {
        header_map.insert(X_ROUTER_PROVIDER, value);
    }
    if let Ok(value) = HeaderValue::from_str(&latency_ms.to_string()) {
        header_map.insert(X_ROUTER_LATENCY_MS, value);
    }
    if let Ok(value) = HeaderValue::from_str(strategy) {
        header_map.insert(X_ROUTER_STRATEGY, value);
    }
    (StatusCode::OK, header_map, Json(body))
}

fn byok_from_headers(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(&X_ROUTER_BYOK_KEY)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn route_fields_from_openai(body: &OpenAiChatRequest) -> RouteHttpRequest {
    let messages = Some(
        body.messages
            .iter()
            .filter_map(|m| serde_json::to_value(m).ok())
            .collect(),
    );
    let tools = body.tools.as_ref().map(|tools| {
        tools
            .iter()
            .filter_map(|t| serde_json::to_value(t).ok())
            .collect()
    });
    RouteHttpRequest {
        messages,
        model: body.model.clone(),
        tools,
        ..Default::default()
    }
}

fn route_fields_from_anthropic(body: &AnthropicMessagesRequest) -> RouteHttpRequest {
    let messages = Some(
        body.messages
            .iter()
            .filter_map(|m| serde_json::to_value(m).ok())
            .collect(),
    );
    let tools = body.tools.as_ref().map(|tools| {
        tools
            .iter()
            .filter_map(|t| serde_json::to_value(t).ok())
            .collect()
    });
    RouteHttpRequest {
        messages,
        model: body.model.clone(),
        tools,
        ..Default::default()
    }
}

/// HTTP errors for inference proxy routes.
#[derive(Debug)]
pub enum ProxyError {
    Route(RouteApiError),
    Translate(String),
    Provider(ProviderError),
    BadGateway(String),
}

impl From<RouteApiError> for ProxyError {
    fn from(value: RouteApiError) -> Self {
        Self::Route(value)
    }
}

impl From<router_core::RouteError> for ProxyError {
    fn from(value: router_core::RouteError) -> Self {
        Self::Route(RouteApiError::from(value))
    }
}

impl From<TranslateError> for ProxyError {
    fn from(value: TranslateError) -> Self {
        Self::Translate(value.to_string())
    }
}

impl From<ProviderError> for ProxyError {
    fn from(value: ProviderError) -> Self {
        Self::Provider(value)
    }
}

impl IntoResponse for ProxyError {
    fn into_response(self) -> axum::response::Response {
        match self {
            Self::Route(err) => err.into_response(),
            Self::Translate(message) => (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "translate_error", "message": message })),
            )
                .into_response(),
            Self::Provider(err) => provider_error_response(err),
            Self::BadGateway(message) => (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": "bad_gateway", "message": message })),
            )
                .into_response(),
        }
    }
}

fn provider_error_response(err: ProviderError) -> axum::response::Response {
    let (status, code, message, body) = match &err {
        ProviderError::Timeout => (
            StatusCode::GATEWAY_TIMEOUT,
            "provider_timeout",
            err.to_string(),
            None,
        ),
        ProviderError::RateLimited { body, .. } => (
            StatusCode::TOO_MANY_REQUESTS,
            "provider_rate_limited",
            err.to_string(),
            Some(body.clone()),
        ),
        ProviderError::Upstream { status, body } => (
            StatusCode::from_u16(*status).unwrap_or(StatusCode::BAD_GATEWAY),
            "provider_upstream_error",
            err.to_string(),
            Some(body.clone()),
        ),
        ProviderError::Auth { status, body } => (
            StatusCode::from_u16(*status).unwrap_or(StatusCode::UNAUTHORIZED),
            "provider_auth_error",
            err.to_string(),
            Some(body.clone()),
        ),
        ProviderError::Network(msg) => (
            StatusCode::BAD_GATEWAY,
            "provider_network_error",
            msg.clone(),
            None,
        ),
        ProviderError::NotConfigured(msg) => (
            StatusCode::SERVICE_UNAVAILABLE,
            "provider_not_configured",
            msg.clone(),
            None,
        ),
        ProviderError::Unsupported(msg) => (
            StatusCode::NOT_IMPLEMENTED,
            "provider_unsupported",
            msg.clone(),
            None,
        ),
        ProviderError::InvalidResponse(msg) => (
            StatusCode::BAD_GATEWAY,
            "provider_invalid_response",
            msg.clone(),
            None,
        ),
        ProviderError::RequestFailed { status, body } => (
            StatusCode::from_u16(*status).unwrap_or(StatusCode::BAD_GATEWAY),
            "provider_request_failed",
            err.to_string(),
            Some(body.clone()),
        ),
    };

    let payload = if let Some(upstream_body) = body {
        json!({
            "error": code,
            "message": message,
            "upstream_body": upstream_body,
        })
    } else {
        json!({
            "error": code,
            "message": message,
        })
    };
    (status, Json(payload)).into_response()
}

#[cfg(test)]
mod tests {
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
        let key = store.issue_routing_key(Uuid::nil(), "__test__", "Test");
        let state = AppState {
            auth: Some(store),
            db: None,
            routing: RouteServices::default(),
            providers,
            telemetry: None,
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

    async fn body_text(response: axum::response::Response) -> String {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        String::from_utf8(bytes.to_vec()).expect("utf8")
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
}

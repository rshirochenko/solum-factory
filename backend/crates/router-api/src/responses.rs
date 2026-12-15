//! OpenAI Responses API MVP — `POST /v1/responses`.
//!
//! Routes via the configured strategy, dispatches through
//! [`router_serving::FailoverExecutor`] (pre-first-byte only), and translates
//! to/from upstream Chat Completions or Anthropic Messages via
//! [`ProviderRegistry`].

use axum::extract::State;
use axum::http::{header::HeaderName, HeaderMap, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use router_auth::AuthContext;
use router_core::Decision;
use router_providers::ProviderError;
use router_serving::{
    build_failover_plan, reject_empty_openai_chat_completion, AttemptError, AttemptFailure,
    FailoverError, FailoverExecutor, FailoverPolicy, FailoverTrace,
};
use router_telemetry::{emit_request_completed, RequestLog};
use router_translate::{
    anthropic_to_openai_response, openai_to_anthropic_request, AnthropicMessagesResponse,
    OpenAiChatMessage, OpenAiChatRequest, OpenAiChatResponse, OpenAiMessageContent,
    OpenAiToAnthropicOptions, OpenAiTool, OpenAiUsage,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Instant;
use uuid::Uuid;

use crate::health::AppState;
use crate::proxy::{X_ROUTER_BYOK_KEY, X_ROUTER_PROVIDER};
use crate::route::{
    build_domain_request, correlation_id, resolve_strategy_name, select_strategy, RouteApiError,
    RouteHttpRequest, X_ROUTER_MODEL, X_ROUTER_STRATEGY,
};
use crate::validated_json::ValidatedJson;

/// Response header carrying the number of failover dispatch attempts.
pub const X_ROUTER_FAILOVER_ATTEMPTS: HeaderName =
    HeaderName::from_static("x-router-failover-attempts");

/// Composable router exposing `POST /v1/responses`.
pub fn responses_router() -> Router<AppState> {
    Router::new().route("/v1/responses", post(create_response))
}

/// OpenAI Responses request (MVP subset).
#[derive(Debug, Clone, Deserialize)]
pub struct ResponsesRequest {
    #[serde(default)]
    pub model: Option<String>,
    pub input: ResponsesInput,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    #[serde(default)]
    pub tools: Option<Vec<Value>>,
    #[serde(default)]
    pub metadata: Option<Value>,
    /// Optional strategy override (also accepted via `x-router-strategy`).
    #[serde(default)]
    pub strategy: Option<String>,
    /// Optional dedicated rescue model id (Issue 14 sibling rescue).
    #[serde(default)]
    pub rescue_model: Option<String>,
}

/// `input` may be a plain string or a list of message-like items.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ResponsesInput {
    Text(String),
    Items(Vec<Value>),
}

/// OpenAI Responses-shaped success body (MVP).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResponsesResponse {
    pub id: String,
    pub object: String,
    pub status: String,
    pub model: String,
    pub output: Vec<ResponsesOutputItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<ResponsesUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResponsesOutputItem {
    #[serde(rename = "type")]
    pub item_type: String,
    pub id: String,
    pub role: String,
    pub content: Vec<ResponsesContentPart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResponsesContentPart {
    #[serde(rename = "type")]
    pub part_type: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ResponsesUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
}

/// `POST /v1/responses` — auth-gated Responses MVP with failover.
pub async fn create_response(
    auth: AuthContext,
    State(state): State<AppState>,
    headers: HeaderMap,
    ValidatedJson(body): ValidatedJson<ResponsesRequest>,
) -> Result<impl IntoResponse, ResponsesError> {
    let started = Instant::now();
    let request_id = correlation_id(&headers);
    let route_body = route_fields_from_responses(&body);
    let strategy_name =
        resolve_strategy_name(&route_body, &headers, &state.routing.default_strategy);
    let domain_req = build_domain_request(
        &route_body,
        &headers,
        state.routing.route_ctx.catalog.as_ref(),
    );
    let candidate_models = domain_req.candidates.models.clone();
    let preferred = domain_req.preferred_provider.clone();
    let strategy = select_strategy(&state.routing, &strategy_name)?;
    let primary = strategy
        .route(&state.routing.route_ctx, domain_req)
        .await
        .map_err(ResponsesError::from)?;

    let rescue_model = body
        .rescue_model
        .clone()
        .or_else(|| {
            primary
                .metadata
                .as_ref()
                .and_then(|m| m.paired_model.clone())
        })
        .filter(|m| !m.is_empty());

    let plan = build_failover_plan(
        state.routing.route_ctx.catalog.as_ref(),
        primary,
        &candidate_models,
        preferred.as_deref(),
        rescue_model.as_deref(),
    );

    let byok = byok_from_headers(&headers);
    let chat_request = responses_to_chat_request(&body)?;
    let metadata = body.metadata.clone();
    let providers = state.providers.clone();

    let executor = FailoverExecutor::new(FailoverPolicy::default());
    let (built, trace) = executor
        .execute(&plan, |decision, _rescued| {
            let providers = providers.clone();
            let mut chat_request = chat_request.clone();
            async move {
                dispatch_responses_upstream(&providers, &decision, &mut chat_request, byok).await
            }
        })
        .await
        .map_err(ResponsesError::from)?;

    let input_tokens = built.usage.as_ref().map(|u| u.input_tokens).unwrap_or(0);
    let output_tokens = built.usage.as_ref().map(|u| u.output_tokens).unwrap_or(0);
    let response = build_responses_body(built, &trace.decision.model, metadata);
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let attempts = trace.attempt_count();
    let failover = responses_failover_flag(attempts, trace.rescued);
    if failover {
        if let (Some(first), Some(last)) = (trace.attempts.first(), trace.attempts.last()) {
            crate::analytics::emit_failover_triggered(
                &state.analytics,
                &auth,
                router_analytics::FailoverTriggeredProps {
                    from_provider: first.provider.to_string(),
                    from_model: first.model.to_string(),
                    to_provider: last.provider.to_string(),
                    to_model: last.model.to_string(),
                    attempts: u32::try_from(attempts).unwrap_or(u32::MAX),
                },
            );
        }
    }
    crate::analytics::emit_request_completed_for_auth(
        &state.analytics,
        &auth,
        crate::analytics::request_completed_props(
            trace.decision.model.to_string(),
            trace.decision.provider.to_string(),
            200,
            false,
            failover,
            latency_ms,
            input_tokens,
            output_tokens,
            0,
            Some("/v1/responses".into()),
        ),
    );
    Ok(responses_success(
        response,
        &trace,
        &strategy_name,
        request_id,
        latency_ms,
        failover,
    ))
}

struct UpstreamCompletion {
    text: String,
    usage: Option<ResponsesUsage>,
}

async fn dispatch_responses_upstream(
    providers: &router_providers::ProviderRegistry,
    decision: &Decision,
    chat_request: &mut OpenAiChatRequest,
    byok: Option<&str>,
) -> Result<UpstreamCompletion, AttemptFailure> {
    chat_request.model = Some(decision.model.to_string());
    chat_request.stream = Some(false);

    match decision.provider.as_str() {
        "openai" => {
            let upstream = providers
                .complete_chat("openai", chat_request, byok)
                .await
                .map_err(map_provider_error)?;
            let chat: OpenAiChatResponse = upstream
                .body_json()
                .map_err(|err| AttemptFailure::new(AttemptError::Other(err.to_string())))?;
            // Reject empty buffered translations before Responses settlement
            // (upstream ValidateBufferedTranslatedCompletion / 85d0be03e074).
            reject_empty_openai_chat_completion(&chat)?;
            Ok(UpstreamCompletion {
                text: extract_openai_text(&chat),
                usage: chat.usage.map(usage_from_openai),
            })
        }
        "anthropic" => {
            let translated = openai_to_anthropic_request(
                chat_request,
                &OpenAiToAnthropicOptions {
                    target_model: Some(decision.model.to_string()),
                    ..Default::default()
                },
            )
            .map_err(|err| AttemptFailure::new(AttemptError::Other(err.to_string())))?;
            let mut translated = translated;
            if translated.max_tokens.is_none() {
                translated.max_tokens = Some(
                    chat_request
                        .max_completion_tokens
                        .or(chat_request.max_tokens)
                        .unwrap_or(4096),
                );
            }
            translated.stream = Some(false);
            let upstream = providers
                .complete_messages("anthropic", &translated, byok)
                .await
                .map_err(map_provider_error)?;
            let anthropic: AnthropicMessagesResponse = upstream
                .body_json()
                .map_err(|err| AttemptFailure::new(AttemptError::Other(err.to_string())))?;
            let openai = anthropic_to_openai_response(&anthropic, Some(decision.model.as_str()))
                .map_err(|err| AttemptFailure::new(AttemptError::Other(err.to_string())))?;
            reject_empty_openai_chat_completion(&openai)?;
            Ok(UpstreamCompletion {
                text: extract_openai_text(&openai),
                usage: openai.usage.map(usage_from_openai),
            })
        }
        other => Err(AttemptFailure::new(AttemptError::Other(format!(
            "unsupported provider '{other}' for /v1/responses"
        )))),
    }
}

fn responses_to_chat_request(body: &ResponsesRequest) -> Result<OpenAiChatRequest, ResponsesError> {
    let mut messages = Vec::new();
    if let Some(instructions) = body
        .instructions
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        messages.push(OpenAiChatMessage {
            role: "system".into(),
            content: Some(OpenAiMessageContent::Text(instructions.to_string())),
            tool_calls: None,
            tool_call_id: None,
            name: None,
            reasoning_content: None,
        });
    }

    match &body.input {
        ResponsesInput::Text(text) => {
            messages.push(OpenAiChatMessage {
                role: "user".into(),
                content: Some(OpenAiMessageContent::Text(text.clone())),
                tool_calls: None,
                tool_call_id: None,
                name: None,
                reasoning_content: None,
            });
        }
        ResponsesInput::Items(items) => {
            for item in items {
                messages.push(message_from_input_item(item)?);
            }
            if messages
                .iter()
                .all(|m| m.role.eq_ignore_ascii_case("system"))
            {
                return Err(ResponsesError::BadRequest(
                    "responses input items must include at least one non-system message".into(),
                ));
            }
        }
    }

    if messages.is_empty() {
        return Err(ResponsesError::BadRequest(
            "responses input must not be empty".into(),
        ));
    }

    let tools = body.tools.as_ref().map(|tools| {
        tools
            .iter()
            .filter_map(|t| serde_json::from_value::<OpenAiTool>(t.clone()).ok())
            .collect::<Vec<_>>()
    });

    Ok(OpenAiChatRequest {
        model: body.model.clone(),
        messages,
        tools: tools.filter(|t| !t.is_empty()),
        max_tokens: body.max_output_tokens,
        max_completion_tokens: body.max_output_tokens,
        stream: Some(false),
        ..Default::default()
    })
}

fn message_from_input_item(item: &Value) -> Result<OpenAiChatMessage, ResponsesError> {
    let role = item
        .get("role")
        .and_then(|r| r.as_str())
        .unwrap_or("user")
        .to_string();

    let content = match item.get("content") {
        None => None,
        Some(Value::String(s)) => Some(OpenAiMessageContent::Text(s.clone())),
        Some(Value::Array(parts)) => {
            let mut text = String::new();
            for part in parts {
                let part_type = part
                    .get("type")
                    .and_then(|t| t.as_str())
                    .unwrap_or("input_text");
                if matches!(part_type, "input_text" | "output_text" | "text") {
                    if let Some(chunk) = part.get("text").and_then(|t| t.as_str()) {
                        text.push_str(chunk);
                    }
                }
            }
            Some(OpenAiMessageContent::Text(text))
        }
        Some(other) => {
            return Err(ResponsesError::BadRequest(format!(
                "unsupported responses input content: {other}"
            )))
        }
    };

    Ok(OpenAiChatMessage {
        role,
        content,
        tool_calls: None,
        tool_call_id: None,
        name: None,
        reasoning_content: None,
    })
}

fn route_fields_from_responses(body: &ResponsesRequest) -> RouteHttpRequest {
    let messages = match &body.input {
        ResponsesInput::Text(text) => Some(vec![json!({
            "role": "user",
            "content": text,
        })]),
        ResponsesInput::Items(items) => Some(items.clone()),
    };
    let mut prompt = None;
    if let ResponsesInput::Text(text) = &body.input {
        prompt = Some(text.clone());
    }
    RouteHttpRequest {
        messages,
        prompt,
        model: body.model.clone(),
        tools: body.tools.clone(),
        strategy: body.strategy.clone(),
        ..Default::default()
    }
}

fn build_responses_body(
    completion: UpstreamCompletion,
    model: &str,
    metadata: Option<Value>,
) -> ResponsesResponse {
    let message_id = format!("msg_{}", Uuid::new_v4().simple());
    ResponsesResponse {
        id: format!("resp_{}", Uuid::new_v4().simple()),
        object: "response".into(),
        status: "completed".into(),
        model: model.to_string(),
        output: vec![ResponsesOutputItem {
            item_type: "message".into(),
            id: message_id,
            role: "assistant".into(),
            content: vec![ResponsesContentPart {
                part_type: "output_text".into(),
                text: completion.text,
            }],
            status: Some("completed".into()),
        }],
        usage: completion.usage,
        metadata,
    }
}

fn extract_openai_text(chat: &OpenAiChatResponse) -> String {
    chat.choices
        .first()
        .and_then(|c| c.message.content.as_ref())
        .map(|content| match content {
            OpenAiMessageContent::Text(text) => text.clone(),
            OpenAiMessageContent::Parts(parts) => parts
                .iter()
                .filter_map(|p| match p {
                    router_translate::openai::OpenAiContentPart::Text { text } => {
                        Some(text.as_str())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(""),
        })
        .unwrap_or_default()
}

fn usage_from_openai(usage: OpenAiUsage) -> ResponsesUsage {
    let total = if usage.total_tokens > 0 {
        usage.total_tokens
    } else {
        usage.prompt_tokens.saturating_add(usage.completion_tokens)
    };
    ResponsesUsage {
        input_tokens: usage.prompt_tokens,
        output_tokens: usage.completion_tokens,
        total_tokens: total,
    }
}

/// True when failover actually ran (multiple attempts) or rescue won.
#[must_use]
pub(crate) fn responses_failover_flag(attempt_count: usize, rescued: bool) -> bool {
    attempt_count > 1 || rescued
}

fn responses_success(
    body: ResponsesResponse,
    trace: &FailoverTrace,
    strategy: &str,
    request_id: String,
    latency_ms: u64,
    failover: bool,
) -> impl IntoResponse {
    let _ = emit_request_completed(&RequestLog::new(
        request_id,
        "/v1/responses",
        trace.decision.model.to_string(),
        trace.decision.provider.to_string(),
        StatusCode::OK.as_u16(),
        latency_ms,
        failover,
        false,
    ));
    let mut header_map = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(&trace.decision.model) {
        header_map.insert(X_ROUTER_MODEL, value);
    }
    if let Ok(value) = HeaderValue::from_str(&trace.decision.provider) {
        header_map.insert(X_ROUTER_PROVIDER, value);
    }
    if let Ok(value) = HeaderValue::from_str(&trace.attempt_count().to_string()) {
        header_map.insert(X_ROUTER_FAILOVER_ATTEMPTS, value);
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

fn map_provider_error(err: ProviderError) -> AttemptFailure {
    match err {
        ProviderError::Timeout => AttemptFailure::new(AttemptError::Timeout),
        ProviderError::RateLimited { body, .. } => {
            AttemptFailure::new(AttemptError::from_status(429, body))
        }
        ProviderError::Upstream { status, body } => {
            AttemptFailure::new(AttemptError::from_status(status, body))
        }
        ProviderError::Auth { status, body } => {
            AttemptFailure::new(AttemptError::from_status(status, body))
        }
        ProviderError::Network(msg) => AttemptFailure::new(AttemptError::Network(msg)),
        ProviderError::NotConfigured(msg) => {
            AttemptFailure::new(AttemptError::from_status(503, msg))
        }
        ProviderError::Unsupported(msg) | ProviderError::InvalidResponse(msg) => {
            AttemptFailure::new(AttemptError::Other(msg))
        }
        ProviderError::RequestFailed { status, body } => {
            AttemptFailure::new(AttemptError::from_status(status, body))
        }
    }
}

/// HTTP errors for `/v1/responses`.
#[derive(Debug)]
pub enum ResponsesError {
    BadRequest(String),
    Route(RouteApiError),
    Failover(FailoverError),
}

impl From<RouteApiError> for ResponsesError {
    fn from(value: RouteApiError) -> Self {
        Self::Route(value)
    }
}

impl From<router_core::RouteError> for ResponsesError {
    fn from(value: router_core::RouteError) -> Self {
        Self::Route(RouteApiError::from(value))
    }
}

impl From<FailoverError> for ResponsesError {
    fn from(value: FailoverError) -> Self {
        Self::Failover(value)
    }
}

impl IntoResponse for ResponsesError {
    fn into_response(self) -> axum::response::Response {
        let (response, failover) = match self {
            Self::BadRequest(message) => (
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "invalid_request", "message": message })),
                )
                    .into_response(),
                false,
            ),
            Self::Route(err) => return err.into_response(),
            Self::Failover(err) => {
                let failover = responses_failover_flag(err.attempts(), false);
                (failover_error_response(err), failover)
            }
        };
        let _ = emit_request_completed(&RequestLog::new(
            Uuid::new_v4().to_string(),
            "/v1/responses",
            "",
            "",
            response.status().as_u16(),
            0,
            failover,
            false,
        ));
        response
    }
}

fn failover_error_response(err: FailoverError) -> axum::response::Response {
    let attempts = err.attempts();
    let failed_models = err.failed_models().to_vec();
    let (status, code, message) = match &err {
        FailoverError::Exhausted { last_error, .. } => (
            status_from_attempt(last_error).unwrap_or(StatusCode::BAD_GATEWAY),
            "failover_exhausted",
            err.to_string(),
        ),
        FailoverError::NonRetryable { error, .. } => (
            status_from_attempt(error).unwrap_or(StatusCode::BAD_REQUEST),
            "failover_non_retryable",
            err.to_string(),
        ),
        FailoverError::Committed { error, .. } => (
            status_from_attempt(error).unwrap_or(StatusCode::BAD_GATEWAY),
            "failover_committed",
            err.to_string(),
        ),
        FailoverError::EmptyPlan => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "failover_empty_plan",
            err.to_string(),
        ),
    };

    let mut header_map = HeaderMap::new();
    if attempts > 0 {
        if let Ok(value) = HeaderValue::from_str(&attempts.to_string()) {
            header_map.insert(X_ROUTER_FAILOVER_ATTEMPTS, value);
        }
    }

    (
        status,
        header_map,
        Json(json!({
            "error": code,
            "message": message,
            "failed_models": failed_models,
            "attempts": attempts,
        })),
    )
        .into_response()
}

fn status_from_attempt(error: &AttemptError) -> Option<StatusCode> {
    error
        .status()
        .and_then(|s| StatusCode::from_u16(s).ok())
        .or(match error {
            AttemptError::Timeout => Some(StatusCode::GATEWAY_TIMEOUT),
            AttemptError::Network(_) => Some(StatusCode::BAD_GATEWAY),
            _ => None,
        })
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
    use tower::ServiceExt;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::route::RouteServices;
    use crate::router::app_router;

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
}

//! Inference proxy: `/v1/chat/completions` + `/v1/messages` (stream + non-stream).

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, header::HeaderName, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bytes::Bytes;

use crate::validated_json::ValidatedJson;
use futures_util::stream::{Stream, StreamExt};
use router_auth::AuthContext;
use router_core::{add_cost_micros, Catalog};
use router_providers::{ProviderByteStream, ProviderError};
use router_serving::shadow_json_for_decision;
use router_sse::{
    map_upstream_stream, passthrough_with_persist, AnthropicToOpenAiSse, OpenAiToAnthropicSse,
    SseError, StreamTelemetry, DEFAULT_SSE_IDLE_TIMEOUT,
};
use router_telemetry::{emit_request_completed, RequestLog, TelemetryRecord, TelemetrySink};
use router_translate::{
    anthropic_to_openai_request, anthropic_to_openai_response, apply_anthropic_sampling_for_model,
    openai_to_anthropic_request, openai_to_anthropic_response, AnthropicMessagesRequest,
    AnthropicMessagesResponse, AnthropicToOpenAiOptions, OpenAiChatRequest, OpenAiChatResponse,
    OpenAiToAnthropicOptions, TranslateError,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::health::AppState;
use crate::route::{
    build_domain_request, correlation_id, resolve_strategy_name, select_strategy, RouteApiError,
    RouteHttpRequest, X_ROUTER_MODEL, X_ROUTER_STRATEGY,
};

/// Response header carrying the selected upstream provider.
pub const X_ROUTER_PROVIDER: HeaderName = HeaderName::from_static("x-router-provider");

/// Response header carrying end-to-end proxy latency in milliseconds.
pub const X_ROUTER_LATENCY_MS: HeaderName = HeaderName::from_static("x-router-latency-ms");

/// Optional BYOK override header (raw upstream API key).
pub const X_ROUTER_BYOK_KEY: HeaderName = HeaderName::from_static("x-router-byok-key");

/// Optional client session id for telemetry / session cost aggregation.
pub const X_SESSION_ID: HeaderName = HeaderName::from_static("x-session-id");

/// `POST /v1/chat/completions` — OpenAI-compatible proxy (stream + non-stream).
pub async fn chat_completions(
    auth: AuthContext,
    State(state): State<AppState>,
    headers: HeaderMap,
    ValidatedJson(body): ValidatedJson<OpenAiChatRequest>,
) -> Result<Response, ProxyError> {
    let started = Instant::now();
    let route_body = route_fields_from_openai(&body);
    let strategy_name =
        resolve_strategy_name(&route_body, &headers, &state.routing.default_strategy);
    let domain_req = build_domain_request(
        &route_body,
        &headers,
        state.routing.route_ctx.catalog.as_ref(),
    );
    let strategy = select_strategy(&state.routing, &strategy_name)?;
    let decision = strategy
        .route(&state.routing.route_ctx, domain_req)
        .await
        .map_err(ProxyError::from)?;

    let byok = byok_from_headers(&headers);
    let client_model = body.model.clone();
    let streaming = body.stream == Some(true);

    let ordinal_tail_shadow = shadow_json_for_decision(&decision);

    if streaming {
        let latency_ms = started.elapsed().as_millis() as u64;
        return stream_chat_completions(
            &state,
            &auth,
            &headers,
            body,
            &decision.model,
            &decision.provider,
            &strategy_name,
            client_model.as_deref(),
            byok,
            latency_ms,
            started,
            ordinal_tail_shadow.clone(),
        )
        .await;
    }

    let response_json = match decision.provider.as_str() {
        "openai" => {
            let mut upstream = body.clone();
            upstream.model = Some(decision.model.to_string());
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
                    target_model: Some(decision.model.to_string()),
                    ..Default::default()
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

    let latency_ms = started.elapsed().as_millis() as u64;
    emit_nonstream_completed(
        &state,
        &auth,
        &decision.model,
        &decision.provider,
        latency_ms,
        "/v1/chat/completions",
    );
    persist_request_telemetry(
        PersistArgs {
            state: &state,
            auth: &auth,
            headers: &headers,
            provider: decision.provider.as_str(),
            model: decision.model.as_str(),
            strategy: &strategy_name,
            latency_ms,
            route: "/v1/chat/completions",
            ordinal_tail_shadow,
        },
        Some(200),
    );
    Ok(proxy_success(
        "/v1/chat/completions",
        response_json,
        &decision.model,
        &decision.provider,
        &strategy_name,
        latency_ms,
        correlation_id(&headers),
        false,
    )
    .into_response())
}

/// `POST /v1/messages` — Anthropic-compatible proxy (stream + non-stream).
pub async fn messages(
    auth: AuthContext,
    State(state): State<AppState>,
    headers: HeaderMap,
    ValidatedJson(body): ValidatedJson<AnthropicMessagesRequest>,
) -> Result<Response, ProxyError> {
    let started = Instant::now();
    let route_body = route_fields_from_anthropic(&body);
    let strategy_name =
        resolve_strategy_name(&route_body, &headers, &state.routing.default_strategy);
    let domain_req = build_domain_request(
        &route_body,
        &headers,
        state.routing.route_ctx.catalog.as_ref(),
    );
    let strategy = select_strategy(&state.routing, &strategy_name)?;
    let decision = strategy
        .route(&state.routing.route_ctx, domain_req)
        .await
        .map_err(ProxyError::from)?;

    let byok = byok_from_headers(&headers);
    let client_model = body.model.clone();
    let streaming = body.stream == Some(true);
    let ordinal_tail_shadow = shadow_json_for_decision(&decision);

    if streaming {
        let latency_ms = started.elapsed().as_millis() as u64;
        return stream_messages(
            &state,
            &auth,
            &headers,
            body,
            &decision.model,
            &decision.provider,
            &strategy_name,
            client_model.as_deref(),
            byok,
            latency_ms,
            started,
            ordinal_tail_shadow.clone(),
        )
        .await;
    }

    let response_json = match decision.provider.as_str() {
        "anthropic" => {
            let mut upstream = body.clone();
            upstream.model = Some(decision.model.to_string());
            if upstream.max_tokens.is_none() {
                upstream.max_tokens = Some(4096);
            }
            upstream.stream = Some(false);
            apply_anthropic_sampling_for_model(&mut upstream, decision.model.as_str());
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
                    target_model: Some(decision.model.to_string()),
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

    let latency_ms = started.elapsed().as_millis() as u64;
    emit_nonstream_completed(
        &state,
        &auth,
        &decision.model,
        &decision.provider,
        latency_ms,
        "/v1/messages",
    );
    persist_request_telemetry(
        PersistArgs {
            state: &state,
            auth: &auth,
            headers: &headers,
            provider: decision.provider.as_str(),
            model: decision.model.as_str(),
            strategy: &strategy_name,
            latency_ms,
            route: "/v1/messages",
            ordinal_tail_shadow,
        },
        Some(200),
    );
    Ok(proxy_success(
        "/v1/messages",
        response_json,
        &decision.model,
        &decision.provider,
        &strategy_name,
        latency_ms,
        correlation_id(&headers),
        false,
    )
    .into_response())
}

#[allow(clippy::too_many_arguments)]
async fn stream_chat_completions(
    state: &AppState,
    auth: &AuthContext,
    headers: &HeaderMap,
    body: OpenAiChatRequest,
    model: &str,
    provider: &str,
    strategy: &str,
    client_model: Option<&str>,
    byok: Option<&str>,
    latency_ms: u64,
    request_started: Instant,
    ordinal_tail_shadow: Option<serde_json::Value>,
) -> Result<Response, ProxyError> {
    let idle = DEFAULT_SSE_IDLE_TIMEOUT;
    let persist = stream_persist_ctx(PersistArgs {
        state,
        auth,
        headers,
        provider,
        model,
        strategy,
        latency_ms,
        route: "/v1/chat/completions",
        ordinal_tail_shadow,
    });
    let request_id = correlation_id(headers);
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
                "/v1/chat/completions",
                model,
                provider,
                strategy,
                latency_ms,
                request_id,
                false,
                request_started,
                passthrough_byte_stream(upstream, idle, persist),
            ))
        }
        "anthropic" => {
            let translated = openai_to_anthropic_request(
                &body,
                &OpenAiToAnthropicOptions {
                    target_model: Some(model.to_string()),
                    ..Default::default()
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
                "/v1/chat/completions",
                model,
                provider,
                strategy,
                latency_ms,
                request_id,
                false,
                request_started,
                translate_byte_stream(
                    upstream,
                    idle,
                    persist,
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
    auth: &AuthContext,
    headers: &HeaderMap,
    body: AnthropicMessagesRequest,
    model: &str,
    provider: &str,
    strategy: &str,
    client_model: Option<&str>,
    byok: Option<&str>,
    latency_ms: u64,
    request_started: Instant,
    ordinal_tail_shadow: Option<serde_json::Value>,
) -> Result<Response, ProxyError> {
    let idle = DEFAULT_SSE_IDLE_TIMEOUT;
    let persist = stream_persist_ctx(PersistArgs {
        state,
        auth,
        headers,
        provider,
        model,
        strategy,
        latency_ms,
        route: "/v1/messages",
        ordinal_tail_shadow,
    });
    let request_id = correlation_id(headers);
    match provider {
        "anthropic" => {
            let mut upstream_req = body;
            upstream_req.model = Some(model.to_string());
            if upstream_req.max_tokens.is_none() {
                upstream_req.max_tokens = Some(4096);
            }
            upstream_req.stream = Some(true);
            apply_anthropic_sampling_for_model(&mut upstream_req, model);
            let upstream = state
                .providers
                .stream_messages("anthropic", &upstream_req, byok)
                .await
                .map_err(ProxyError::from)?;
            Ok(sse_response(
                "/v1/messages",
                model,
                provider,
                strategy,
                latency_ms,
                request_id,
                false,
                request_started,
                passthrough_byte_stream(upstream, idle, persist),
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
                "/v1/messages",
                model,
                provider,
                strategy,
                latency_ms,
                request_id,
                false,
                request_started,
                translate_byte_stream(
                    upstream,
                    idle,
                    persist,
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

/// Context for a single streaming request's telemetry + PostHog emit.
#[derive(Clone)]
struct StreamPersistCtx {
    sink: Option<Arc<dyn TelemetrySink>>,
    analytics: Arc<dyn router_analytics::AnalyticsEmitter>,
    installation_id: Uuid,
    api_key_id: Uuid,
    session_id: String,
    provider: String,
    model: String,
    strategy: String,
    route_latency_ms: i64,
    route: String,
    ordinal_tail_shadow: Option<serde_json::Value>,
}

struct PersistArgs<'a> {
    state: &'a AppState,
    auth: &'a AuthContext,
    headers: &'a HeaderMap,
    provider: &'a str,
    model: &'a str,
    strategy: &'a str,
    latency_ms: u64,
    route: &'a str,
    ordinal_tail_shadow: Option<serde_json::Value>,
}

fn stream_persist_ctx(args: PersistArgs<'_>) -> StreamPersistCtx {
    StreamPersistCtx {
        sink: args.state.telemetry.clone(),
        analytics: args.state.analytics.clone(),
        installation_id: args.auth.installation_id,
        api_key_id: args.auth.api_key_id,
        session_id: session_id_from_headers(args.headers),
        provider: args.provider.to_string(),
        model: args.model.to_string(),
        strategy: args.strategy.to_string(),
        route_latency_ms: args.latency_ms as i64,
        route: args.route.to_string(),
        ordinal_tail_shadow: args.ordinal_tail_shadow,
    }
}

fn persist_request_telemetry(args: PersistArgs<'_>, status_code: Option<i32>) {
    let Some(sink) = args.state.telemetry.clone() else {
        return;
    };
    let mut row = TelemetryRecord::request(
        args.auth.installation_id,
        Some(args.auth.api_key_id),
        session_id_from_headers(args.headers),
        args.provider.to_string(),
        args.model.to_string(),
        args.strategy.to_string(),
    );
    row.route_latency_ms = Some(args.latency_ms as i64);
    row.status_code = status_code;
    row.ordinal_tail_shadow = args.ordinal_tail_shadow;
    let Some(handle) = tokio::runtime::Handle::try_current().ok() else {
        tracing::warn!("no tokio runtime; dropping request telemetry persist");
        return;
    };
    handle.spawn(async move {
        if let Err(err) = sink.record(row).await {
            tracing::warn!(error = %err, "failed to persist request telemetry");
        }
    });
}

fn session_id_from_headers(headers: &HeaderMap) -> String {
    headers
        .get(&X_SESSION_ID)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("anon-{}", Uuid::new_v4()))
}

fn spawn_stream_telemetry(persist: StreamPersistCtx, telemetry: StreamTelemetry, records: u64) {
    if records == 0 {
        return;
    }
    let usage = telemetry.usage.unwrap_or_default();
    let input_tokens = i32::try_from(usage.input_tokens).unwrap_or(i32::MAX);
    let output_tokens = i32::try_from(usage.output_tokens).unwrap_or(i32::MAX);
    let cost_micros = estimate_stream_cost_micros(&persist.model, &persist.provider, &usage);
    let ttft_ms = telemetry
        .ttft
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));

    crate::analytics::emit_request_completed(
        &persist.analytics,
        &persist.api_key_id.to_string(),
        crate::analytics::request_completed_props(
            persist.model.clone(),
            persist.provider.clone(),
            200,
            true,
            false,
            persist.route_latency_ms.max(0) as u64,
            usage.input_tokens,
            usage.output_tokens,
            cost_micros,
            Some(persist.route.clone()),
        ),
    );

    let Some(sink) = persist.sink.clone() else {
        return;
    };
    let Some(handle) = tokio::runtime::Handle::try_current().ok() else {
        tracing::warn!("no tokio runtime; dropping SSE stream telemetry persist");
        return;
    };
    handle.spawn(async move {
        let mut row = TelemetryRecord::request(
            persist.installation_id,
            Some(persist.api_key_id),
            persist.session_id,
            persist.provider,
            persist.model,
            persist.strategy,
        );
        row.route_latency_ms = Some(persist.route_latency_ms);
        row.ttft_ms = ttft_ms;
        row.input_tokens = input_tokens;
        row.output_tokens = output_tokens;
        row.cost_micros = cost_micros;
        row.status_code = Some(200);
        row.ordinal_tail_shadow = persist.ordinal_tail_shadow;
        if let Err(err) = sink.record(row).await {
            tracing::warn!(error = %err, "failed to persist SSE stream telemetry");
        }
    });
}

fn estimate_stream_cost_micros(
    model: &str,
    provider: &str,
    usage: &router_sse::StreamUsage,
) -> i64 {
    let catalog = router_core::StaticCatalog;
    let Some(entry) = catalog.by_id(model) else {
        return 0;
    };
    // Exact provider match only — no primary-binding fallback (keeps `==` vs `!=`
    // distinguishable under mutation testing).
    let Some(binding) = entry.providers.iter().find(|b| b.provider == provider) else {
        return 0;
    };
    let input = i64::try_from(usage.input_tokens).unwrap_or(i64::MAX);
    let output = i64::try_from(usage.output_tokens).unwrap_or(i64::MAX);
    add_cost_micros(
        binding.price.input_cost_micros(input),
        binding.price.output_cost_micros(output),
    )
}

fn passthrough_byte_stream(
    upstream: ProviderByteStream,
    idle: Duration,
    persist: StreamPersistCtx,
) -> impl Stream<Item = Result<Bytes, Infallible>> + Send {
    passthrough_with_persist(upstream, idle, move |_reason, telemetry, records| {
        spawn_stream_telemetry(persist, telemetry, records);
    })
    .map(|item| {
        let out = match item {
            Ok(bytes) => bytes,
            Err(err) => Bytes::from(sse_error_frame(&err)),
        };
        Ok::<Bytes, Infallible>(out)
    })
}

fn translate_byte_stream<P, F>(
    upstream: ProviderByteStream,
    idle: Duration,
    persist: StreamPersistCtx,
    push: P,
    finish: F,
) -> impl Stream<Item = Result<Bytes, Infallible>> + Send
where
    P: FnMut(&[u8]) -> Result<Vec<Bytes>, SseError> + Send + 'static,
    F: FnMut() -> Result<Vec<Bytes>, SseError> + Send + 'static,
{
    // Observe + persist on the upstream wire format (same lifecycle as passthrough),
    // then translate frames for the client. Idle is enforced once upstream.
    let observed: Pin<Box<dyn Stream<Item = Result<Bytes, SseError>> + Send>> = Box::pin(
        passthrough_with_persist(upstream, idle, move |_reason, telemetry, records| {
            spawn_stream_telemetry(persist, telemetry, records);
        }),
    );
    // Upstream idle already applied; use a large idle here so translate drain is not cut short.
    map_upstream_stream(observed, Duration::from_secs(3_600), push, finish).map(|item| {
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

/// Emits `request completed` when the SSE body is dropped (end or disconnect).
struct SseCompletionLog {
    log: RequestLog,
    started: Instant,
}

impl Drop for SseCompletionLog {
    fn drop(&mut self) {
        self.log.latency_ms = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let _ = emit_request_completed(&self.log);
    }
}

#[allow(clippy::too_many_arguments)]
fn sse_response<S>(
    route: &str,
    model: &str,
    provider: &str,
    strategy: &str,
    header_latency_ms: u64,
    request_id: String,
    failover: bool,
    request_started: Instant,
    stream: S,
) -> Response
where
    S: Stream<Item = Result<Bytes, Infallible>> + Send + 'static,
{
    // Defer structured completion until the body finishes / is cancelled — do not
    // claim "request completed" when only response headers are ready.
    let completion = Arc::new(SseCompletionLog {
        log: RequestLog::new(
            request_id,
            route,
            model,
            provider,
            StatusCode::OK.as_u16(),
            header_latency_ms,
            failover,
            true,
        ),
        started: request_started,
    });
    let stream = {
        let hold = completion;
        stream.map(move |item| {
            let _keep_alive = &hold;
            item
        })
    };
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
    if let Ok(value) = HeaderValue::from_str(&header_latency_ms.to_string()) {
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

#[allow(clippy::too_many_arguments)]
fn proxy_success(
    route: &str,
    body: Value,
    model: &str,
    provider: &str,
    strategy: &str,
    latency_ms: u64,
    request_id: String,
    failover: bool,
) -> impl IntoResponse {
    let _ = emit_request_completed(&RequestLog::new(
        request_id,
        route,
        model,
        provider,
        StatusCode::OK.as_u16(),
        latency_ms,
        failover,
        false,
    ));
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

fn emit_nonstream_completed(
    state: &AppState,
    auth: &AuthContext,
    model: &str,
    provider: &str,
    latency_ms: u64,
    route: &str,
) {
    crate::analytics::emit_request_completed_for_auth(
        &state.analytics,
        auth,
        crate::analytics::request_completed_props(
            model,
            provider,
            200,
            false,
            false,
            latency_ms,
            0,
            0,
            0,
            Some(route.to_string()),
        ),
    );
}

pub(crate) fn byok_from_headers(headers: &HeaderMap) -> Option<&str> {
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
    /// Tool `$ref` expansion exceeded budget (upstream DispatchErrorToolSchemaTooLarge).
    ToolSchemaTooLarge,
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
        if value.is_schema_inline_budget() {
            Self::ToolSchemaTooLarge
        } else {
            Self::Translate(value.to_string())
        }
    }
}

impl From<ProviderError> for ProxyError {
    fn from(value: ProviderError) -> Self {
        Self::Provider(value)
    }
}

impl IntoResponse for ProxyError {
    fn into_response(self) -> axum::response::Response {
        let response = match self {
            Self::Route(err) => return err.into_response(),
            Self::Translate(message) => (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "translate_error", "message": message })),
            )
                .into_response(),
            Self::ToolSchemaTooLarge => (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": {
                        "type": "invalid_request_error",
                        "message": "Tool schema is too large after $ref expansion.",
                    }
                })),
            )
                .into_response(),
            Self::Provider(err) => provider_error_response(err),
            Self::BadGateway(message) => (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": "bad_gateway", "message": message })),
            )
                .into_response(),
        };
        let _ = emit_request_completed(&RequestLog::new(
            Uuid::new_v4().to_string(),
            "/v1/proxy",
            "",
            "",
            response.status().as_u16(),
            0,
            false,
            false,
        ));
        response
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
}

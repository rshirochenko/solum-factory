//! Inference proxy: `/v1/chat/completions` + `/v1/messages` (stream + non-stream).

mod errors;
#[cfg(test)]
mod tests;

pub use errors::ProxyError;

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
use router_core::{add_cost_micros, Catalog, Decision};
use router_providers::ProviderByteStream;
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
    OpenAiToAnthropicOptions,
};
use serde_json::Value;
use uuid::Uuid;

use crate::health::AppState;
use crate::route::{
    build_domain_request, correlation_id, resolve_strategy_name, select_strategy, RouteHttpRequest,
    X_ROUTER_MODEL, X_ROUTER_STRATEGY,
};

/// Response header carrying the selected upstream provider.
pub const X_ROUTER_PROVIDER: HeaderName = HeaderName::from_static("x-router-provider");

/// Response header carrying end-to-end proxy latency in milliseconds.
pub const X_ROUTER_LATENCY_MS: HeaderName = HeaderName::from_static("x-router-latency-ms");

/// Optional BYOK override header (raw upstream API key).
pub const X_ROUTER_BYOK_KEY: HeaderName = HeaderName::from_static("x-router-byok-key");

/// Optional client session id for telemetry / session cost aggregation.
pub const X_SESSION_ID: HeaderName = HeaderName::from_static("x-session-id");

/// Shared request-prep for `chat_completions` / `messages`: strategy resolve + route + shadow.
struct PreparedProxyRoute {
    strategy_name: String,
    decision: Decision,
    ordinal_tail_shadow: Option<serde_json::Value>,
}

async fn prepare_proxy_route(
    state: &AppState,
    headers: &HeaderMap,
    route_body: &RouteHttpRequest,
) -> Result<PreparedProxyRoute, ProxyError> {
    let strategy_name = resolve_strategy_name(route_body, headers, &state.routing.default_strategy);
    let domain_req = build_domain_request(
        route_body,
        headers,
        state.routing.route_ctx.catalog.as_ref(),
    );
    let strategy = select_strategy(&state.routing, &strategy_name)?;
    let decision = strategy
        .route(&state.routing.route_ctx, domain_req)
        .await
        .map_err(ProxyError::from)?;
    let ordinal_tail_shadow = shadow_json_for_decision(&decision);
    Ok(PreparedProxyRoute {
        strategy_name,
        decision,
        ordinal_tail_shadow,
    })
}

/// `POST /v1/chat/completions` — OpenAI-compatible proxy (stream + non-stream).
pub async fn chat_completions(
    auth: AuthContext,
    State(state): State<AppState>,
    headers: HeaderMap,
    ValidatedJson(body): ValidatedJson<OpenAiChatRequest>,
) -> Result<Response, ProxyError> {
    let started = Instant::now();
    let route_body = route_fields_from_openai(&body);
    let PreparedProxyRoute {
        strategy_name,
        decision,
        ordinal_tail_shadow,
    } = prepare_proxy_route(&state, &headers, &route_body).await?;

    let byok = byok_from_headers(&headers);
    let client_model = body.model.clone();
    let streaming = body.stream == Some(true);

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
    let PreparedProxyRoute {
        strategy_name,
        decision,
        ordinal_tail_shadow,
    } = prepare_proxy_route(&state, &headers, &route_body).await?;

    let byok = byok_from_headers(&headers);
    let client_model = body.model.clone();
    let streaming = body.stream == Some(true);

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

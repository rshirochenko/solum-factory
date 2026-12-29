//! Streaming handlers and SSE byte-stream helpers for the inference proxy.

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{header, header::HeaderValue, HeaderMap, StatusCode};
use axum::response::Response;
use bytes::Bytes;
use futures_util::stream::{Stream, StreamExt};
use router_auth::AuthContext;
use router_providers::ProviderByteStream;
use router_sse::{
    map_upstream_stream, passthrough_with_persist, AnthropicToOpenAiSse, OpenAiToAnthropicSse,
    SseError, DEFAULT_SSE_IDLE_TIMEOUT,
};
use router_telemetry::{emit_request_completed, RequestLog};
use router_translate::{
    anthropic_to_openai_request, apply_anthropic_sampling_for_model, fit_anthropic_request_images,
    openai_to_anthropic_request, AnthropicMessagesRequest, AnthropicToOpenAiOptions,
    OpenAiChatRequest, OpenAiToAnthropicOptions,
};

use crate::health::AppState;
use crate::route::{correlation_id, X_ROUTER_MODEL, X_ROUTER_STRATEGY};

use super::errors::ProxyError;
use super::telemetry::{
    chrono_now, spawn_stream_telemetry, stream_persist_ctx, PersistArgs, StreamPersistCtx,
};
use super::{X_ROUTER_LATENCY_MS, X_ROUTER_PROVIDER};

#[allow(clippy::too_many_arguments)]
pub(super) async fn stream_chat_completions(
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
            apply_anthropic_sampling_for_model(&mut translated, model);
            fit_anthropic_request_images(&mut translated, provider);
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
pub(super) async fn stream_messages(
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
            fit_anthropic_request_images(&mut upstream_req, provider);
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

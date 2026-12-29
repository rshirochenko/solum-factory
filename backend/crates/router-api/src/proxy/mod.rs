//! Inference proxy: `/v1/chat/completions` + `/v1/messages` (stream + non-stream).

mod errors;
mod fields;
mod stream;
mod telemetry;
#[cfg(test)]
mod tests;

pub use errors::ProxyError;
pub(crate) use fields::byok_from_headers;

use std::time::Instant;

use axum::extract::State;
use axum::http::{header::HeaderName, HeaderMap};
use axum::response::{IntoResponse, Response};

use crate::validated_json::ValidatedJson;
use router_auth::AuthContext;
use router_core::Decision;
use router_serving::shadow_json_for_decision;
use router_translate::{
    anthropic_to_openai_request, anthropic_to_openai_response, apply_anthropic_sampling_for_model,
    fit_anthropic_request_images, openai_to_anthropic_request, openai_to_anthropic_response,
    AnthropicMessagesRequest, AnthropicMessagesResponse, AnthropicToOpenAiOptions,
    OpenAiChatRequest, OpenAiChatResponse, OpenAiToAnthropicOptions,
};

use crate::health::AppState;
use crate::route::{
    build_domain_request, correlation_id, resolve_strategy_name, select_strategy, RouteHttpRequest,
};

use fields::{proxy_success, route_fields_from_anthropic, route_fields_from_openai};
use stream::{stream_chat_completions, stream_messages};
use telemetry::{emit_nonstream_completed, persist_request_telemetry, PersistArgs};

// Keep `proxy::tests` (`use super::*`) compiling after the submodule split without
// editing the moved test file: re-surface the parent imports tests relied on.
#[cfg(test)]
use crate::route::X_ROUTER_MODEL;
#[cfg(test)]
use axum::http::{header, HeaderValue, StatusCode};
#[cfg(test)]
use serde_json::Value;
#[cfg(test)]
use std::time::Duration;
#[cfg(test)]
use telemetry::estimate_stream_cost_micros;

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
            apply_anthropic_sampling_for_model(&mut translated, decision.model.as_str());
            fit_anthropic_request_images(&mut translated, decision.provider.as_str());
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
            fit_anthropic_request_images(&mut upstream, decision.provider.as_str());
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

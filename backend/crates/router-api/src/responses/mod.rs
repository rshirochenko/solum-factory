//! OpenAI Responses API MVP — `POST /v1/responses`.
//!
//! Routes via the configured strategy, dispatches through
//! [`router_serving::FailoverExecutor`] (pre-first-byte only), and translates
//! to/from upstream Chat Completions or Anthropic Messages via
//! [`ProviderRegistry`].

mod convert;
mod errors;
#[cfg(test)]
mod tests;
mod types;

pub use errors::ResponsesError;
pub use types::{
    ResponsesContentPart, ResponsesIncompleteDetails, ResponsesInput, ResponsesOutputItem,
    ResponsesRequest, ResponsesResponse, ResponsesUsage,
};

use axum::extract::State;
use axum::http::{header::HeaderName, HeaderMap, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use router_auth::AuthContext;
use router_core::Decision;
use router_serving::{
    build_failover_plan, reject_empty_openai_chat_completion, AttemptError, AttemptFailure,
    FailoverExecutor, FailoverPolicy, FailoverTrace,
};
use router_telemetry::{emit_request_completed, RequestLog};
use router_translate::{
    anthropic_to_openai_response, apply_anthropic_sampling_for_model, fit_anthropic_request_images,
    openai_to_anthropic_request, previous_response_id_requires_native, AnthropicMessagesResponse,
    OpenAiChatRequest, OpenAiChatResponse, OpenAiToAnthropicOptions,
};
use std::time::Instant;

#[cfg(test)]
#[allow(unused_imports)]
use convert::extract_openai_reasoning;
#[cfg(test)]
#[allow(unused_imports)]
use convert::usage_from_openai;
use convert::{
    build_responses_body, completion_from_openai_chat, native_responses_request_body,
    responses_to_chat_request, route_fields_from_responses, UpstreamCompletion,
};
use errors::map_provider_error;
#[cfg(test)]
#[allow(unused_imports)]
use errors::status_from_attempt;

use crate::health::AppState;
use crate::proxy::{X_ROUTER_BYOK_KEY, X_ROUTER_PROVIDER};
use crate::route::{
    build_domain_request, correlation_id, resolve_strategy_name, select_strategy, X_ROUTER_MODEL,
    X_ROUTER_STRATEGY,
};
use crate::validated_json::ValidatedJson;

/// Response header carrying the number of failover dispatch attempts.
pub const X_ROUTER_FAILOVER_ATTEMPTS: HeaderName =
    HeaderName::from_static("x-router-failover-attempts");

/// Composable router exposing `POST /v1/responses`.
pub fn responses_router() -> Router<AppState> {
    Router::new().route("/v1/responses", post(create_response))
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

    let native_previous =
        previous_response_id_requires_native(body.previous_response_id.as_deref());
    let mut plan = build_failover_plan(
        state.routing.route_ctx.catalog.as_ref(),
        primary,
        &candidate_models,
        preferred.as_deref(),
        rescue_model.as_deref(),
    );
    if native_previous {
        // Prior turns exist only on OpenAI Responses — never answer from a
        // translated provider that only sees the new input (#3117).
        plan = filter_plan_openai_only(plan).ok_or_else(|| {
            ResponsesError::BadRequest(TRANSLATION_COMPATIBLE_PROVIDER_UNAVAILABLE.into())
        })?;
    }

    let byok = byok_from_headers(&headers);
    let chat_request = if native_previous {
        None
    } else {
        Some(responses_to_chat_request(&body)?)
    };
    let native_request = native_previous.then(|| body.clone());
    let metadata = body.metadata.clone();
    let providers = state.providers.clone();

    let executor = FailoverExecutor::new(FailoverPolicy::default());
    let (built, trace) = executor
        .execute(&plan, |decision, _rescued| {
            let providers = providers.clone();
            let chat_request = chat_request.clone();
            let native_request = native_request.clone();
            async move {
                if let Some(req) = native_request.as_ref() {
                    dispatch_native_previous_response(&providers, &decision, req, byok).await
                } else if let Some(mut chat_request) = chat_request {
                    dispatch_responses_upstream(&providers, &decision, &mut chat_request, byok)
                        .await
                } else {
                    Err(AttemptFailure::new(AttemptError::Other(
                        "chat request required without previous_response_id".into(),
                    )))
                }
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

/// Error when only a translated provider is available for a native-only turn.
pub const TRANSLATION_COMPATIBLE_PROVIDER_UNAVAILABLE: &str =
    "translation-compatible provider unavailable for previous_response_id";

fn filter_plan_openai_only(
    plan: router_serving::FailoverPlan,
) -> Option<router_serving::FailoverPlan> {
    let is_openai = |d: &Decision| d.provider.as_str() == "openai";
    let primary = if is_openai(&plan.primary) {
        plan.primary.clone()
    } else {
        plan.fallbacks
            .iter()
            .chain(plan.rescue.iter())
            .find(|d| is_openai(d))
            .cloned()?
    };
    let fallbacks: Vec<_> = plan
        .fallbacks
        .into_iter()
        .filter(|d| is_openai(d) && (d.provider != primary.provider || d.model != primary.model))
        .collect();
    let rescue = plan.rescue.filter(|d| is_openai(d));
    Some(
        router_serving::FailoverPlan::new(primary)
            .with_fallbacks(fallbacks)
            .with_rescue(rescue),
    )
}

async fn dispatch_native_previous_response(
    providers: &router_providers::ProviderRegistry,
    decision: &Decision,
    body: &ResponsesRequest,
    byok: Option<&str>,
) -> Result<UpstreamCompletion, AttemptFailure> {
    if decision.provider.as_str() != "openai" {
        return Err(AttemptFailure::new(AttemptError::Other(
            TRANSLATION_COMPATIBLE_PROVIDER_UNAVAILABLE.into(),
        )));
    }
    let native = native_responses_request_body(body, decision.model.as_str());
    let bytes = serde_json::to_vec(&native)
        .map_err(|err| AttemptFailure::new(AttemptError::Other(err.to_string())))?;
    let upstream = providers
        .complete_responses_raw("openai", &bytes, decision.model.as_str(), byok)
        .await
        .map_err(map_provider_error)?;
    let value: serde_json::Value = upstream
        .body_json()
        .map_err(|err| AttemptFailure::new(AttemptError::Other(err.to_string())))?;
    let usage = value.get("usage").map(|u| {
        let input = u
            .get("input_tokens")
            .or_else(|| u.get("prompt_tokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let output = u
            .get("output_tokens")
            .or_else(|| u.get("completion_tokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let total = u
            .get("total_tokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(input.saturating_add(output));
        types::ResponsesUsage {
            input_tokens: input,
            output_tokens: output,
            total_tokens: total,
        }
    });
    Ok(UpstreamCompletion {
        text: String::new(),
        usage,
        incomplete_reason: None,
        reasoning: None,
        native_body: Some(value),
    })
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
            // Length caps settle as incomplete (#3311).
            reject_empty_openai_chat_completion(&chat)?;
            Ok(completion_from_openai_chat(chat))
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
            apply_anthropic_sampling_for_model(&mut translated, decision.model.as_str());
            fit_anthropic_request_images(&mut translated, decision.provider.as_str());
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
            Ok(completion_from_openai_chat(openai))
        }
        other => Err(AttemptFailure::new(AttemptError::Other(format!(
            "unsupported provider '{other}' for /v1/responses"
        )))),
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

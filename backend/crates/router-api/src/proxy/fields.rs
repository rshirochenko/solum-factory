//! Request-field helpers and non-stream success responses for the inference proxy.

use axum::http::{header::HeaderValue, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use router_telemetry::{emit_request_completed, RequestLog};
use router_translate::{
    claude_code_route_structural_body, AnthropicMessagesRequest, OpenAiChatRequest,
};
use serde_json::Value;

use crate::route::{RouteHttpRequest, X_ROUTER_MODEL, X_ROUTER_STRATEGY};

use super::{X_ROUTER_BYOK_KEY, X_ROUTER_LATENCY_MS, X_ROUTER_PROVIDER, X_SESSION_ID};

pub(crate) fn byok_from_headers(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(&X_ROUTER_BYOK_KEY)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(super) fn session_id_from_headers(headers: &HeaderMap) -> String {
    headers
        .get(&X_SESSION_ID)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("anon-{}", uuid::Uuid::new_v4()))
}

pub(super) fn route_fields_from_openai(body: &OpenAiChatRequest) -> RouteHttpRequest {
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

pub(super) fn route_fields_from_anthropic(body: &AnthropicMessagesRequest) -> RouteHttpRequest {
    let routing = compact_anthropic_for_routing(body);
    let messages = Some(
        routing
            .messages
            .iter()
            .filter_map(|m| serde_json::to_value(m).ok())
            .collect(),
    );
    let tools = routing.tools.as_ref().map(|tools| {
        tools
            .iter()
            .filter_map(|t| serde_json::to_value(t).ok())
            .collect()
    });
    RouteHttpRequest {
        messages,
        model: routing.model.clone(),
        tools,
        ..Default::default()
    }
}

/// Compact oversized Claude Code tool payloads on a clone used only for routing.
fn compact_anthropic_for_routing(body: &AnthropicMessagesRequest) -> AnthropicMessagesRequest {
    let Ok(raw) = serde_json::to_vec(body) else {
        return body.clone();
    };
    let compacted = claude_code_route_structural_body(&raw);
    serde_json::from_slice(&compacted).unwrap_or_else(|_| body.clone())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn proxy_success(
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

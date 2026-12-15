//! Proxy HTTP error mapping for `/v1/chat/completions` and `/v1/messages`.

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use router_providers::ProviderError;
use router_telemetry::{emit_request_completed, RequestLog};
use router_translate::TranslateError;
use serde_json::json;
use uuid::Uuid;

use crate::route::RouteApiError;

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

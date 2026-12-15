//! HTTP error mapping for `POST /v1/responses`.

use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use router_providers::ProviderError;
use router_serving::{AttemptError, AttemptFailure, FailoverError};
use router_telemetry::{emit_request_completed, RequestLog};
use serde_json::json;
use uuid::Uuid;

use super::responses_failover_flag;
use super::X_ROUTER_FAILOVER_ATTEMPTS;
use crate::route::RouteApiError;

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

pub(super) fn failover_error_response(err: FailoverError) -> axum::response::Response {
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

pub(super) fn status_from_attempt(error: &AttemptError) -> Option<StatusCode> {
    error
        .status()
        .and_then(|s| StatusCode::from_u16(s).ok())
        .or(match error {
            AttemptError::Timeout => Some(StatusCode::GATEWAY_TIMEOUT),
            AttemptError::Network(_) => Some(StatusCode::BAD_GATEWAY),
            _ => None,
        })
}

pub(super) fn map_provider_error(err: ProviderError) -> AttemptFailure {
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

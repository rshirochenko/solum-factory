//! `POST /v1/messages/count_tokens` — Anthropic pre-flight with local fallback.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use router_auth::AuthContext;
use router_serving::{
    count_tokens_should_fallback, local_count_tokens_estimate, plan_count_tokens, CountTokensPlan,
    COUNT_TOKENS_UPSTREAM_BUDGET,
};
use serde_json::{json, Value};
use tokio::time::timeout;

use crate::health::AppState;
use crate::proxy::{byok_from_headers, ProxyError};

/// `POST /v1/messages/count_tokens`.
///
/// Upstream gateway / BYOK gateway keys / Anthropic exclusions / routing models
/// / missing Anthropic credentials answer with a local byte-length estimate.
/// Otherwise the Anthropic answer is authoritative (5s budget); retryable
/// upstream faults fall back to the local estimate.
pub async fn count_tokens(
    _auth: AuthContext,
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ProxyError> {
    let model = parse_model_field(&body);
    let byok = byok_from_headers(&headers);
    let reachable = state.providers.anthropic_credential_reachable(byok);
    let plan = plan_count_tokens(
        model.as_deref(),
        &state.gateway_providers,
        &state.excluded_providers,
        reachable,
    );

    if matches!(plan, CountTokensPlan::LocalEstimate) {
        return Ok(local_estimate_response(&body));
    }

    match timeout(
        COUNT_TOKENS_UPSTREAM_BUDGET,
        state.providers.count_tokens(&body, byok),
    )
    .await
    {
        Ok(Ok(upstream)) => Ok((
            upstream.status,
            [(
                header::CONTENT_TYPE,
                header::HeaderValue::from_static("application/json"),
            )],
            upstream.body,
        )
            .into_response()),
        Ok(Err(err)) => {
            // ProviderError already classifies retryability; buffered HTTP status
            // is unused on this path (pass 0).
            if count_tokens_should_fallback(Some(&err), 0) {
                return Ok(local_estimate_response(&body));
            }
            Err(ProxyError::Provider(err))
        }
        Err(_elapsed) => Ok(local_estimate_response(&body)),
    }
}

fn parse_model_field(body: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(body).ok()?;
    value
        .get("model")
        .and_then(|m| m.as_str())
        .map(|s| s.to_string())
}

fn local_estimate_response(body: &[u8]) -> Response {
    let tokens = local_count_tokens_estimate(body);
    (StatusCode::OK, Json(json!({ "input_tokens": tokens }))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_providers::ProviderError;

    #[test]
    fn client_fault_does_not_fall_back_to_local() {
        let err = ProviderError::RequestFailed {
            status: 400,
            body: "bad".into(),
        };
        assert!(!count_tokens_should_fallback(Some(&err), 0));
    }

    #[test]
    fn rate_limited_falls_back_to_local() {
        let err = ProviderError::RateLimited {
            retry_after: None,
            body: "slow".into(),
        };
        assert!(count_tokens_should_fallback(Some(&err), 0));
    }
}

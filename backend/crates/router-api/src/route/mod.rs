//! `POST /v1/route` — decision-only routing (no upstream LLM call).

mod error;
mod strategy;
mod types;

#[cfg(test)]
mod tests;

pub use error::RouteApiError;
pub use types::{
    RouteHttpRequest, RouteHttpResponse, RouteServices, StrategiesResponse, X_ROUTER_MODEL,
    X_ROUTER_STRATEGY,
};

pub(crate) use strategy::{build_domain_request, resolve_strategy_name, select_strategy};

#[cfg(test)]
#[allow(unused_imports)]
use strategy::messages_have_images;

use std::time::Instant;

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use router_auth::AuthContext;
use router_telemetry::{emit_request_completed, resolve_request_id, RequestLog};

/// Correlation id from Cloudflare / client headers (falls back to a new UUID).
pub(crate) fn correlation_id(headers: &HeaderMap) -> String {
    resolve_request_id(
        headers.get("cf-ray").and_then(|v| v.to_str().ok()),
        headers.get("x-request-id").and_then(|v| v.to_str().ok()),
    )
}

/// `GET /v1/route/strategies` — auth-gated strategy inventory.
pub async fn list_strategies(
    _auth: AuthContext,
    State(state): State<crate::health::AppState>,
) -> Json<StrategiesResponse> {
    Json(StrategiesResponse {
        default: state.routing.default_strategy.clone(),
        strategies: state.routing.available_strategies.clone(),
    })
}

/// `POST /v1/route` — auth-gated decision-only routing.
pub async fn route(
    _auth: AuthContext,
    State(state): State<crate::health::AppState>,
    headers: HeaderMap,
    Json(body): Json<RouteHttpRequest>,
) -> Result<impl IntoResponse, RouteApiError> {
    let started = Instant::now();
    let strategy_name = resolve_strategy_name(&body, &headers, &state.routing.default_strategy);
    let domain_req =
        build_domain_request(&body, &headers, state.routing.route_ctx.catalog.as_ref());
    let strategy = select_strategy(&state.routing, &strategy_name)?;
    let decision = strategy
        .route(&state.routing.route_ctx, domain_req)
        .await
        .map_err(RouteApiError::from)?;
    let latency_ms = started.elapsed().as_millis() as u64;
    let response = RouteHttpResponse::from((decision, latency_ms));
    // Decision-only route never failovers.
    let _ = emit_request_completed(&RequestLog::new(
        correlation_id(&headers),
        "/v1/route",
        response.model.clone(),
        response.provider.clone(),
        StatusCode::OK.as_u16(),
        latency_ms,
        false,
        false,
    ));

    let mut header_map = HeaderMap::new();
    header_map.insert(
        X_ROUTER_MODEL,
        HeaderValue::from_str(&response.model).unwrap_or_else(|_| HeaderValue::from_static("")),
    );
    if let Ok(value) = HeaderValue::from_str(&strategy_name) {
        header_map.insert(X_ROUTER_STRATEGY, value);
    }

    Ok((StatusCode::OK, header_map, Json(response)))
}

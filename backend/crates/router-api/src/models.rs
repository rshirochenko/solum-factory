//! `GET /v1/models` + `GET /v1/models/{model}` Anthropic passthrough.

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use router_auth::AuthContext;
use router_providers::is_valid_model_path_segment;
use serde_json::json;

use crate::health::AppState;
use crate::proxy::{byok_from_headers, ProxyError};

/// `GET /v1/models` — passthrough to Anthropic when credentials exist.
pub async fn list_models(
    _auth: AuthContext,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ProxyError> {
    passthrough_models(&state, &headers, "/v1/models", None).await
}

/// `GET /v1/models/{model}` — reject malformed `:model` segments with Anthropic 404.
pub async fn get_model(
    _auth: AuthContext,
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(model): Path<String>,
) -> Result<Response, ProxyError> {
    if !is_valid_model_path_segment(&model) {
        return Ok(unknown_model_response());
    }
    let path = format!("/v1/models/{model}");
    passthrough_models(&state, &headers, &path, None).await
}

async fn passthrough_models(
    state: &AppState,
    headers: &HeaderMap,
    path: &str,
    raw_path: Option<&str>,
) -> Result<Response, ProxyError> {
    let byok = byok_from_headers(headers);
    let upstream = state
        .providers
        .anthropic_passthrough(Method::GET, path, raw_path, None, None, byok)
        .await
        .map_err(ProxyError::from)?;

    Ok((
        upstream.status,
        [(
            header::CONTENT_TYPE,
            header::HeaderValue::from_static("application/json"),
        )],
        upstream.body,
    )
        .into_response())
}

fn unknown_model_response() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({
            "type": "error",
            "error": {
                "type": "not_found_error",
                "message": "Unknown model."
            }
        })),
    )
        .into_response()
}

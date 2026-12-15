//! `GET /v1/models` + `GET /v1/models/{model}` Anthropic passthrough.

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use router_auth::AuthContext;
use router_providers::is_valid_model_path_segment;
use serde::Deserialize;
use serde_json::json;

use crate::health::AppState;
use crate::proxy::{byok_from_headers, ProxyError};

#[derive(Debug, Default, Deserialize)]
pub struct ModelsQuery {
    #[serde(default)]
    pub limit: Option<String>,
    #[serde(flatten)]
    pub extra: std::collections::HashMap<String, String>,
}

/// `GET /v1/models` — passthrough to Anthropic when credentials exist.
pub async fn list_models(
    _auth: AuthContext,
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ModelsQuery>,
) -> Result<Response, ProxyError> {
    passthrough_models(&state, &headers, "/v1/models", None, query_string(&query)).await
}

/// `GET /v1/models/{model}` — reject malformed `:model` segments with Anthropic 404.
pub async fn get_model(
    _auth: AuthContext,
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(model): Path<String>,
    Query(query): Query<ModelsQuery>,
) -> Result<Response, ProxyError> {
    if !is_valid_model_path_segment(&model) {
        return Ok(unknown_model_response());
    }
    let path = format!("/v1/models/{model}");
    passthrough_models(&state, &headers, &path, None, query_string(&query)).await
}

async fn passthrough_models(
    state: &AppState,
    headers: &HeaderMap,
    path: &str,
    raw_path: Option<&str>,
    query: Option<String>,
) -> Result<Response, ProxyError> {
    let byok = byok_from_headers(headers);
    let upstream = state
        .providers
        .anthropic_passthrough(Method::GET, path, raw_path, query.as_deref(), None, byok)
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

fn query_string(query: &ModelsQuery) -> Option<String> {
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    if let Some(limit) = query.limit.as_deref().filter(|s| !s.is_empty()) {
        pairs.push(("limit", limit));
    }
    for (k, v) in &query.extra {
        if k != "limit" && !v.is_empty() {
            pairs.push((k.as_str(), v.as_str()));
        }
    }
    if pairs.is_empty() {
        return None;
    }
    let mut out = String::new();
    for (i, (k, v)) in pairs.iter().enumerate() {
        if i > 0 {
            out.push('&');
        }
        out.push_str(k);
        out.push('=');
        out.push_str(v);
    }
    Some(out)
}

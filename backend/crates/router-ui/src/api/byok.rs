use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::Json;
use chrono::Utc;
use router_auth::byok_fingerprint;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::UiError;
use crate::session::{require_admin, require_admin_mutation};
use crate::state::AdminUiState;
use crate::store::{ByokRecord, ByokView};

#[derive(Debug, Deserialize)]
pub(crate) struct UpsertByokRequest {
    pub api_key: String,
}

pub(crate) async fn list_byok(
    State(state): State<AdminUiState>,
    headers: HeaderMap,
) -> Result<Json<Vec<ByokView>>, UiError> {
    require_admin(&state.admin_auth, &headers)?;
    Ok(Json(state.store.list_byok().await?))
}

pub(crate) async fn upsert_byok(
    State(state): State<AdminUiState>,
    method: Method,
    headers: HeaderMap,
    Path(provider): Path<String>,
    Json(body): Json<UpsertByokRequest>,
) -> Result<(StatusCode, Json<ByokView>), UiError> {
    require_admin_mutation(&state.admin_auth, &method, &headers)?;

    let provider = provider.trim().to_ascii_lowercase();
    if provider.is_empty() {
        return Err(UiError::BadRequest("provider required".into()));
    }
    let api_key = body.api_key.trim();
    if api_key.is_empty() {
        return Err(UiError::BadRequest("api_key required".into()));
    }

    let ciphertext = state.encryptor.encrypt(
        api_key.as_bytes(),
        &state.installation_external_id,
        &provider,
    )?;
    let (fingerprint, prefix, suffix) = byok_fingerprint(api_key);

    let record = ByokRecord {
        provider: provider.clone(),
        key_ciphertext: ciphertext,
        key_prefix: prefix,
        key_suffix: suffix,
        key_fingerprint: fingerprint,
        updated_at: Utc::now(),
    };
    let view = state.store.upsert_byok(record).await?;
    Ok((StatusCode::OK, Json(view)))
}

pub(crate) async fn delete_byok(
    State(state): State<AdminUiState>,
    method: Method,
    headers: HeaderMap,
    Path(provider): Path<String>,
) -> Result<(StatusCode, Json<Value>), UiError> {
    require_admin_mutation(&state.admin_auth, &method, &headers)?;
    let provider = provider.trim().to_ascii_lowercase();
    state.store.delete_byok(&provider).await?;
    Ok((
        StatusCode::OK,
        Json(json!({ "ok": true, "provider": provider })),
    ))
}

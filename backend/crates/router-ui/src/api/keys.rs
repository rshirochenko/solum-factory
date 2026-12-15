use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::Json;
use router_analytics::{hash_distinct_id, AnalyticsEvent, ApiKeyCreatedProps};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::UiError;
use crate::session::{require_admin, require_admin_mutation};
use crate::state::AdminUiState;
use crate::store::{ApiKeyView, CreatedApiKey};

#[derive(Debug, Deserialize, Default)]
pub(crate) struct CreateKeyRequest {
    pub name: Option<String>,
}

pub(crate) async fn list_keys(
    State(state): State<AdminUiState>,
    headers: HeaderMap,
) -> Result<Json<Vec<ApiKeyView>>, UiError> {
    require_admin(&state.admin_auth, &headers)?;
    Ok(Json(state.store.list_keys().await?))
}

pub(crate) async fn create_key(
    State(state): State<AdminUiState>,
    method: Method,
    headers: HeaderMap,
    Json(body): Json<CreateKeyRequest>,
) -> Result<(StatusCode, Json<CreatedApiKey>), UiError> {
    require_admin_mutation(&state.admin_auth, &method, &headers)?;
    let created = state.store.create_key(body.name).await?;
    state.analytics.emit(AnalyticsEvent::api_key_created(
        hash_distinct_id(&state.installation_external_id),
        ApiKeyCreatedProps {
            scope: "routing".into(),
            key_id: Some(created.id.clone()),
        },
    ));
    Ok((StatusCode::CREATED, Json(created)))
}

pub(crate) async fn revoke_key(
    State(state): State<AdminUiState>,
    method: Method,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<Value>), UiError> {
    require_admin_mutation(&state.admin_auth, &method, &headers)?;
    state.store.revoke_key(&id).await?;
    Ok((StatusCode::OK, Json(json!({ "ok": true, "id": id }))))
}

use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;

use crate::error::UiError;
use crate::session::require_admin;
use crate::state::{AdminUiState, StatusResponse};

pub(crate) async fn status(
    State(state): State<AdminUiState>,
    headers: HeaderMap,
) -> Result<Json<StatusResponse>, UiError> {
    require_admin(&state.admin_auth, &headers)?;
    Ok(Json(state.status()))
}

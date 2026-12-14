//! Admin usage metrics backed by Postgres views.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use router_db::UsageDashboard;

use crate::error::UiError;
use crate::session::require_admin;
use crate::state::AdminUiState;

pub(crate) async fn usage(
    State(state): State<AdminUiState>,
    headers: HeaderMap,
) -> Result<Json<UsageDashboard>, UiError> {
    require_admin(&state.admin_auth, &headers)?;
    Ok(Json(state.usage.usage_dashboard().await?))
}

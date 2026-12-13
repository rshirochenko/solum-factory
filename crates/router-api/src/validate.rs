//! `GET /validate` — bearer key check.

use axum::Json;
use router_auth::AuthContext;
use serde::{Deserialize, Serialize};

/// Response body for a successful `/validate` call.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValidateResponse {
    pub valid: bool,
    pub installation: ValidatedInstallation,
    pub shared: bool,
}

/// Installation subset returned by `/validate`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValidatedInstallation {
    pub id: String,
    pub name: String,
}

/// Confirm the presented `rk_` key is active.
pub async fn validate(auth: AuthContext) -> Json<ValidateResponse> {
    Json(ValidateResponse {
        valid: true,
        installation: ValidatedInstallation {
            id: auth.installation_id.to_string(),
            name: auth.installation_name,
        },
        // Solum MVP has no credential subjects yet; treat keys as shared.
        shared: true,
    })
}

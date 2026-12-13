use axum::{http::StatusCode, Json};
use serde::{Deserialize, Serialize};

/// JSON body for `/healthz`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HealthResponse {
    pub status: String,
}

/// Plain-text body for `/livez`.
pub type LiveResponse = &'static str;

/// Process liveness probe — always 200 when the process can answer.
pub async fn livez() -> (StatusCode, LiveResponse) {
    (StatusCode::OK, "ok")
}

/// Process health probe — JSON status for operators and smoke tests.
pub async fn healthz() -> (StatusCode, Json<HealthResponse>) {
    (
        StatusCode::OK,
        Json(HealthResponse {
            status: "ok".to_string(),
        }),
    )
}

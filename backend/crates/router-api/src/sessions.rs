//! `GET /v1/sessions/:id/cost` — session spend scoped to the caller's key.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use router_auth::{AuthContext, AuthStore, HasAuthStore};
use router_db::PostgresTelemetrySink;
use router_telemetry::{SessionCostSummary, TelemetryError, TelemetrySink};
use serde::Serialize;
use serde_json::json;

use crate::health::AppState;

/// State that can supply a [`TelemetrySink`] for session cost queries.
pub trait HasTelemetrySink: Send + Sync {
    fn telemetry_sink(&self) -> Option<&dyn TelemetrySink>;
}

/// JSON body for a successful session cost response.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SessionCostResponse {
    pub session_id: String,
    pub cost_micros: i64,
    pub cost_usd: f64,
    pub cost_usd_str: String,
    pub request_count: u64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub models: Vec<SessionModelCostResponse>,
}

/// Per-model breakdown in [`SessionCostResponse`].
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SessionModelCostResponse {
    pub provider: String,
    pub model: String,
    pub cost_micros: i64,
    pub request_count: u64,
    pub input_tokens: i64,
    pub output_tokens: i64,
}

impl From<SessionCostSummary> for SessionCostResponse {
    fn from(value: SessionCostSummary) -> Self {
        Self {
            session_id: value.session_id,
            cost_micros: value.cost_micros,
            cost_usd: value.cost_usd,
            cost_usd_str: value.cost_usd_str,
            request_count: value.request_count,
            input_tokens: value.input_tokens,
            output_tokens: value.output_tokens,
            models: value
                .models
                .into_iter()
                .map(|m| SessionModelCostResponse {
                    provider: m.provider,
                    model: m.model,
                    cost_micros: m.cost_micros,
                    request_count: m.request_count,
                    input_tokens: m.input_tokens,
                    output_tokens: m.output_tokens,
                })
                .collect(),
        }
    }
}

/// Errors returned by the session cost handler.
#[derive(Debug)]
pub enum SessionCostError {
    TelemetryUnavailable,
    Failed(String),
}

impl From<TelemetryError> for SessionCostError {
    fn from(value: TelemetryError) -> Self {
        match value {
            TelemetryError::Unavailable => Self::TelemetryUnavailable,
            TelemetryError::Failed(msg) => Self::Failed(msg),
        }
    }
}

impl IntoResponse for SessionCostError {
    fn into_response(self) -> Response {
        let (status, code) = match &self {
            Self::TelemetryUnavailable => {
                (StatusCode::SERVICE_UNAVAILABLE, "telemetry_unavailable")
            }
            Self::Failed(_) => (StatusCode::INTERNAL_SERVER_ERROR, "telemetry_error"),
        };
        (status, Json(json!({ "error": code }))).into_response()
    }
}

/// Composable router for session endpoints (safe to `.merge` alongside Issue #9 routes).
///
/// Uses [`SessionCostState`] (or any [`HasAuthStore`] + [`HasTelemetrySink`] state)
/// so HTTP tests can inject [`InMemoryTelemetrySink`][router_telemetry::InMemoryTelemetrySink]
/// without touching `AppState` / `router-bin`.
pub fn sessions_router<S>() -> Router<S>
where
    S: HasAuthStore + HasTelemetrySink + Clone + Send + Sync + 'static,
{
    Router::new().route("/v1/sessions/{id}/cost", get(get_session_cost::<S>))
}

/// Routes mounted on the shared [`AppState`] (Postgres-backed sink from the pool).
pub fn sessions_router_for_app() -> Router<AppState> {
    Router::new().route("/v1/sessions/{id}/cost", get(get_session_cost_app))
}

/// `GET /v1/sessions/:id/cost` against an injected [`TelemetrySink`].
pub async fn get_session_cost<S>(
    State(state): State<S>,
    auth: AuthContext,
    Path(session_id): Path<String>,
) -> Result<Json<SessionCostResponse>, SessionCostError>
where
    S: HasTelemetrySink,
{
    let Some(sink) = state.telemetry_sink() else {
        return Err(SessionCostError::TelemetryUnavailable);
    };

    let summary = sink
        .session_cost(auth.installation_id, auth.api_key_id, &session_id)
        .await?;

    Ok(Json(SessionCostResponse::from(summary)))
}

/// `GET /v1/sessions/:id/cost` for production [`AppState`].
///
/// Prefers an injected [`TelemetrySink`] (smoke / in-memory), otherwise builds a
/// [`PostgresTelemetrySink`] from the configured pool.
pub async fn get_session_cost_app(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(session_id): Path<String>,
) -> Result<Json<SessionCostResponse>, SessionCostError> {
    if let Some(sink) = state.telemetry_sink() {
        let summary = sink
            .session_cost(auth.installation_id, auth.api_key_id, &session_id)
            .await?;
        return Ok(Json(SessionCostResponse::from(summary)));
    }

    let Some(pool) = state.db() else {
        return Err(SessionCostError::TelemetryUnavailable);
    };

    let sink = PostgresTelemetrySink::new(pool.clone());
    let summary = sink
        .session_cost(auth.installation_id, auth.api_key_id, &session_id)
        .await?;

    Ok(Json(SessionCostResponse::from(summary)))
}

/// Test / compose helper: auth store + telemetry sink without Postgres.
#[derive(Clone)]
pub struct SessionCostState {
    pub auth: Option<Arc<dyn AuthStore>>,
    pub telemetry: Option<Arc<dyn TelemetrySink>>,
}

impl SessionCostState {
    #[must_use]
    pub fn new(auth: Arc<dyn AuthStore>, telemetry: Arc<dyn TelemetrySink>) -> Self {
        Self {
            auth: Some(auth),
            telemetry: Some(telemetry),
        }
    }
}

impl HasAuthStore for SessionCostState {
    fn auth_store(&self) -> Option<&dyn AuthStore> {
        self.auth.as_deref()
    }
}

impl HasTelemetrySink for SessionCostState {
    fn telemetry_sink(&self) -> Option<&dyn TelemetrySink> {
        self.telemetry.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use router_auth::key::{api_token_fingerprint, generate_routing_key};
    use router_auth::{MemoryAuthStore, ResolvedApiKey};
    use router_telemetry::{InMemoryTelemetrySink, TelemetryRecord};
    use tower::ServiceExt;
    use uuid::Uuid;

    fn seed_key(
        store: &MemoryAuthStore,
        installation_id: Uuid,
        api_key_id: Uuid,
        name: &str,
    ) -> String {
        let raw = generate_routing_key().unwrap();
        let (hash, _, _) = api_token_fingerprint(&raw);
        store.insert(ResolvedApiKey {
            installation_id,
            installation_external_id: name.into(),
            installation_name: name.into(),
            api_key_id,
            api_key_scope: "routing".into(),
            key_hash: hash,
        });
        raw
    }

    async fn body_json(response: axum::response::Response) -> serde_json::Value {
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        serde_json::from_slice(&bytes).expect("json")
    }

    #[tokio::test]
    async fn session_cost_without_key_is_unauthorized() {
        let sink: Arc<dyn TelemetrySink> = Arc::new(InMemoryTelemetrySink::new());
        // Auth store present so a missing bearer maps to 401 (not store-unavailable).
        let state = SessionCostState::new(Arc::new(MemoryAuthStore::new()), sink);

        let response = sessions_router()
            .with_state(state)
            .oneshot(
                Request::builder()
                    .uri("/v1/sessions/sess-1/cost")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn app_router_session_cost_without_key_is_unauthorized() {
        let response = crate::app_router(AppState::default())
            .oneshot(
                Request::builder()
                    .uri("/v1/sessions/sess-1/cost")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn session_cost_scopes_to_caller_installation_and_key() {
        let inst_a = Uuid::from_u128(100);
        let inst_b = Uuid::from_u128(200);
        let key_a_id = Uuid::from_u128(101);
        let key_b_id = Uuid::from_u128(201);

        let auth = Arc::new(MemoryAuthStore::new());
        let raw_a = seed_key(&auth, inst_a, key_a_id, "alpha");
        let raw_b = seed_key(&auth, inst_b, key_b_id, "beta");

        let sink = Arc::new(InMemoryTelemetrySink::new());
        let mut row_a = TelemetryRecord::request(
            inst_a,
            Some(key_a_id),
            "sess-shared",
            "openai",
            "gpt-4.1-mini",
            "stub",
        );
        row_a.route_latency_ms = Some(15);
        row_a.cost_micros = 1_250_000;
        row_a.input_tokens = 40;
        row_a.output_tokens = 10;
        sink.record(row_a).await.unwrap();

        let mut row_b = TelemetryRecord::request(
            inst_b,
            Some(key_b_id),
            "sess-shared",
            "anthropic",
            "claude-haiku-4-5",
            "stub",
        );
        row_b.route_latency_ms = Some(22);
        row_b.cost_micros = 9_000_000;
        sink.record(row_b).await.unwrap();

        let state = SessionCostState::new(auth, sink);
        let app = sessions_router().with_state(state);

        let response_a = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v1/sessions/sess-shared/cost")
                    .header("authorization", format!("Bearer {raw_a}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response_a.status(), StatusCode::OK);
        let body_a = body_json(response_a).await;
        assert_eq!(body_a["cost_micros"], 1_250_000);
        assert_eq!(body_a["request_count"], 1);
        assert_eq!(body_a["models"][0]["model"], "gpt-4.1-mini");

        let response_b = app
            .oneshot(
                Request::builder()
                    .uri("/v1/sessions/sess-shared/cost")
                    .header("authorization", format!("Bearer {raw_b}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response_b.status(), StatusCode::OK);
        let body_b = body_json(response_b).await;
        assert_eq!(body_b["cost_micros"], 9_000_000);
        assert_eq!(body_b["request_count"], 1);
        // Must not include installation A's spend.
        assert_ne!(body_b["cost_micros"], 1_250_000);
    }
}

//! `POST /v1/route` — decision-only routing (no upstream LLM call).

use std::sync::Arc;
use std::time::Instant;

use axum::extract::State;
use axum::http::{header::HeaderName, HeaderMap, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use router_auth::AuthContext;
use router_core::{
    filter_candidates, Candidates, Decision, FilterRequest, Request as RouteRequest, RouteCtx,
    RouteError, RoutingMetadata, StaticCatalog, Strategy,
};
use router_hmm::{HmmStrategy, StubStrategy, DEFAULT_BASELINE_MODEL};
use router_telemetry::{emit_request_completed, resolve_request_id, RequestLog};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Response header carrying the selected model id.
pub const X_ROUTER_MODEL: HeaderName = HeaderName::from_static("x-router-model");

/// Optional strategy override header.
pub const X_ROUTER_STRATEGY: HeaderName = HeaderName::from_static("x-router-strategy");

/// Correlation id from Cloudflare / client headers (falls back to a new UUID).
pub(crate) fn correlation_id(headers: &HeaderMap) -> String {
    resolve_request_id(
        headers.get("cf-ray").and_then(|v| v.to_str().ok()),
        headers.get("x-request-id").and_then(|v| v.to_str().ok()),
    )
}

/// Shared routing stack held in [`crate::health::AppState`].
#[derive(Clone)]
pub struct RouteServices {
    pub route_ctx: RouteCtx,
    pub stub: Arc<StubStrategy>,
    pub hmm: Arc<dyn Strategy>,
    pub default_strategy: String,
    pub available_strategies: Vec<String>,
}

impl Default for RouteServices {
    fn default() -> Self {
        Self::with_baseline(DEFAULT_BASELINE_MODEL, "stub")
    }
}

impl RouteServices {
    /// Build in-process stub + HMM(stub-classifier) strategies over [`StaticCatalog`].
    pub fn with_baseline(
        baseline_model: impl Into<String>,
        default_strategy: impl Into<String>,
    ) -> Self {
        let baseline = baseline_model.into();
        let catalog = Arc::new(StaticCatalog);
        let stub = Arc::new(StubStrategy::new(baseline));
        let hmm: Arc<dyn Strategy> = Arc::new(HmmStrategy::with_defaults(Arc::new(
            router_classifier::StubClassifier,
        )));
        Self {
            route_ctx: RouteCtx::new(catalog),
            stub,
            hmm,
            default_strategy: default_strategy.into(),
            available_strategies: vec!["stub".into(), "hmm".into()],
        }
    }
}

impl std::fmt::Debug for RouteServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RouteServices")
            .field("default_strategy", &self.default_strategy)
            .field("available_strategies", &self.available_strategies)
            .field("baseline", &self.stub.baseline_model())
            .finish()
    }
}

/// JSON body for `POST /v1/route`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RouteHttpRequest {
    /// Anthropic/OpenAI-style messages (text content extracted for classify prompt).
    #[serde(default)]
    pub messages: Option<Vec<Value>>,
    /// Free-form prompt when messages are absent.
    #[serde(default)]
    pub prompt: Option<String>,
    /// Optional client session id (preview path does not pin).
    #[serde(default)]
    pub session_id: Option<String>,
    /// Force a specific catalog model id.
    #[serde(default)]
    pub force_model: Option<String>,
    /// Strategy name (`stub` | `hmm`). Falls back to process default / header.
    #[serde(default)]
    pub strategy: Option<String>,
    /// Tool definitions; presence sets `has_tools`.
    #[serde(default)]
    pub tools: Option<Vec<Value>>,
    /// Soft/hard model exclusions applied before strategy selection.
    #[serde(default)]
    pub excluded_models: Option<Vec<String>>,
    /// Preferred upstream provider binding.
    #[serde(default)]
    pub preferred_provider: Option<String>,
    /// Capability hints (`images`, `tools`, …).
    #[serde(default)]
    pub capabilities: Option<Vec<String>>,
    /// Caller-requested model; non-auto values become `force_model` when unset.
    #[serde(default)]
    pub model: Option<String>,
}

/// JSON body returned by `POST /v1/route`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RouteHttpResponse {
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub reason: String,
    pub route_latency_ms: u64,
    pub metadata: Option<RoutingMetadata>,
}

impl From<(Decision, u64)> for RouteHttpResponse {
    fn from((decision, route_latency_ms): (Decision, u64)) -> Self {
        Self {
            provider: decision.provider.into_inner(),
            model: decision.model.into_inner(),
            effort: decision.effort,
            reason: decision.reason,
            route_latency_ms,
            metadata: decision.metadata,
        }
    }
}

/// Strategies listing for `GET /v1/route/strategies`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StrategiesResponse {
    pub default: String,
    pub strategies: Vec<String>,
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
    let domain_req = build_domain_request(&body, state.routing.route_ctx.catalog.as_ref());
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

pub(crate) fn resolve_strategy_name(
    body: &RouteHttpRequest,
    headers: &HeaderMap,
    default: &str,
) -> String {
    if let Some(name) = body
        .strategy
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return name.to_ascii_lowercase();
    }
    if let Some(value) = headers.get(&X_ROUTER_STRATEGY) {
        if let Ok(raw) = value.to_str() {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return trimmed.to_ascii_lowercase();
            }
        }
    }
    default.to_ascii_lowercase()
}

pub(crate) fn select_strategy<'a>(
    routing: &'a RouteServices,
    name: &str,
) -> Result<&'a dyn Strategy, RouteApiError> {
    match name {
        "stub" | "baseline" => Ok(routing.stub.as_ref()),
        "hmm" | "hmm_stub" | "stub_hmm" => Ok(routing.hmm.as_ref()),
        other => Err(RouteApiError::BadRequest(format!(
            "unknown strategy '{other}'; available: {}",
            routing.available_strategies.join(", ")
        ))),
    }
}

pub(crate) fn build_domain_request(
    body: &RouteHttpRequest,
    catalog: &dyn router_core::Catalog,
) -> RouteRequest {
    let require_tools = body.tools.as_ref().is_some_and(|tools| !tools.is_empty())
        || body
            .capabilities
            .as_ref()
            .is_some_and(|caps| caps.iter().any(|c| c.eq_ignore_ascii_case("tools")));
    let require_images = body
        .capabilities
        .as_ref()
        .is_some_and(|caps| caps.iter().any(|c| c.eq_ignore_ascii_case("images")))
        || messages_have_images(body.messages.as_deref());

    let excluded = body.excluded_models.clone().unwrap_or_default();
    let mut candidates = filter_candidates(
        catalog,
        &FilterRequest {
            installation_excluded_models: excluded,
            preferred_provider: body.preferred_provider.clone(),
            require_images,
            require_tools,
            ..FilterRequest::default()
        },
    );

    // If filtering emptied the pool (e.g. no capability match), fall back to
    // the full catalog so stub baseline can still answer deterministically.
    if candidates.models.is_empty() {
        candidates = Candidates {
            models: catalog.model_ids(),
            ..Candidates::default()
        };
    }

    let force_model = body.force_model.clone().or_else(|| {
        body.model.as_ref().and_then(|m| {
            let trimmed = m.trim();
            if trimmed.is_empty() || is_auto_model(trimmed) {
                None
            } else {
                Some(trimmed.to_string())
            }
        })
    });

    RouteRequest {
        candidates,
        force_model: force_model.map(Into::into),
        has_tools: require_tools,
        has_images: require_images,
        skip_session_pin: true,
        preferred_provider: body.preferred_provider.clone().map(Into::into),
        session_pin: None,
    }
}

fn is_auto_model(model: &str) -> bool {
    matches!(
        model.to_ascii_lowercase().as_str(),
        "auto" | "weave-auto" | "router" | "router-auto"
    )
}

fn messages_have_images(messages: Option<&[Value]>) -> bool {
    let Some(messages) = messages else {
        return false;
    };
    messages.iter().any(|msg| match msg.get("content") {
        Some(Value::Array(parts)) => parts.iter().any(|part| {
            part.get("type")
                .and_then(|t| t.as_str())
                .is_some_and(|t| t.contains("image"))
        }),
        _ => false,
    })
}

/// HTTP errors for `/v1/route`.
#[derive(Debug)]
pub enum RouteApiError {
    BadRequest(String),
    NoEligibleProvider,
    Unavailable(String),
}

impl From<RouteError> for RouteApiError {
    fn from(value: RouteError) -> Self {
        match value {
            RouteError::NoEligibleProvider | RouteError::AllowlistEmptiesPool => {
                Self::NoEligibleProvider
            }
            RouteError::Unavailable(msg) => Self::Unavailable(msg),
            RouteError::InvalidKnobs(msg) => Self::BadRequest(msg),
        }
    }
}

impl IntoResponse for RouteApiError {
    fn into_response(self) -> axum::response::Response {
        let (status, code, message) = match &self {
            Self::BadRequest(msg) => (StatusCode::BAD_REQUEST, "invalid_request", msg.clone()),
            Self::NoEligibleProvider => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "no_eligible_provider",
                "no eligible provider for request".into(),
            ),
            Self::Unavailable(msg) => (
                StatusCode::SERVICE_UNAVAILABLE,
                "routing_unavailable",
                msg.clone(),
            ),
        };
        let _ = emit_request_completed(&RequestLog::new(
            uuid::Uuid::new_v4().to_string(),
            "/v1/route",
            "",
            "",
            status.as_u16(),
            0,
            false,
            false,
        ));
        (status, Json(json!({ "error": code, "message": message }))).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::health::AppState;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use router_auth::{generate_routing_key, MemoryAuthStore};
    use tower::ServiceExt;
    use uuid::Uuid;

    #[test]
    fn correlation_id_prefers_cf_ray_then_x_request_id() {
        let mut headers = HeaderMap::new();
        headers.insert("cf-ray", HeaderValue::from_static("ray-abc"));
        headers.insert("x-request-id", HeaderValue::from_static("xid-1"));
        assert_eq!(correlation_id(&headers), "ray-abc");

        let mut headers = HeaderMap::new();
        headers.insert("x-request-id", HeaderValue::from_static("xid-2"));
        assert_eq!(correlation_id(&headers), "xid-2");

        let generated = correlation_id(&HeaderMap::new());
        assert!(!generated.is_empty());
        assert_ne!(generated, "xyzzy");
    }

    fn state_with_key() -> (AppState, String) {
        let store = Arc::new(MemoryAuthStore::new());
        let raw = store
            .issue_routing_key(Uuid::nil(), "__test__", "Test")
            .unwrap();
        let state = AppState {
            auth: Some(store),
            db: None,
            routing: RouteServices::default(),
            providers: std::sync::Arc::new(router_providers::ProviderRegistry::empty()),
            telemetry: None,
            analytics: std::sync::Arc::new(router_analytics::NoopEmitter),
        };
        (state, raw)
    }

    async fn body_json(response: axum::response::Response) -> Value {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).expect("json")
    }

    #[tokio::test]
    async fn route_requires_auth() {
        let app = crate::router::app_router(AppState::default());
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/route")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"prompt":"hi"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn route_returns_deterministic_stub_decision() {
        let (state, key) = state_with_key();
        let app = crate::router::app_router(state);
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/route")
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {key}"))
                    .body(Body::from(
                        r#"{"messages":[{"role":"user","content":"hello"}],"strategy":"stub"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(&X_ROUTER_MODEL)
                .and_then(|v| v.to_str().ok()),
            Some(DEFAULT_BASELINE_MODEL)
        );
        let body = body_json(response).await;
        assert_eq!(body["model"], DEFAULT_BASELINE_MODEL);
        assert_eq!(body["provider"], "anthropic");
        assert_eq!(body["reason"], "stub:baseline");
        assert_eq!(body["effort"], "low");
        assert!(body["route_latency_ms"].as_u64().is_some());
        assert_eq!(body["metadata"]["strategy"], "stub");
    }

    #[tokio::test]
    async fn invalid_key_is_unauthorized() {
        let (state, _) = state_with_key();
        let app = crate::router::app_router(state);
        let bogus = generate_routing_key().unwrap();
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/route")
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {bogus}"))
                    .body(Body::from(r#"{"prompt":"hi"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn force_model_honoured() {
        let (state, key) = state_with_key();
        let app = crate::router::app_router(state);
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/route")
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {key}"))
                    .body(Body::from(
                        r#"{"prompt":"hi","force_model":"gpt-4.1-mini"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_json(response).await;
        assert_eq!(body["model"], "gpt-4.1-mini");
        assert_eq!(body["provider"], "openai");
        assert_eq!(body["reason"], "force_model");
    }

    #[tokio::test]
    async fn strategies_endpoint_lists_stub_and_hmm() {
        let (state, key) = state_with_key();
        let app = crate::router::app_router(state);
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/v1/route/strategies")
                    .header("authorization", format!("Bearer {key}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_json(response).await;
        assert_eq!(body["default"], "stub");
        let strategies = body["strategies"].as_array().unwrap();
        assert!(strategies.iter().any(|s| s == "stub"));
        assert!(strategies.iter().any(|s| s == "hmm"));
    }

    #[tokio::test]
    async fn hmm_strategy_uses_stub_classifier_without_upstream() {
        let (state, key) = state_with_key();
        let app = crate::router::app_router(state);
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/route")
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {key}"))
                    .header("x-router-strategy", "hmm")
                    .body(Body::from(r#"{"prompt":"hello"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_json(response).await;
        assert!(body["model"].as_str().is_some_and(|m| !m.is_empty()));
        assert!(body["provider"].as_str().is_some_and(|p| !p.is_empty()));
        assert!(body["reason"]
            .as_str()
            .is_some_and(|r| r.contains("hmm_selection")));
        assert_eq!(body["metadata"]["strategy"], "hmm");
    }

    #[test]
    fn messages_have_images_detects_multipart_image_parts_only() {
        assert!(!messages_have_images(None));
        assert!(!messages_have_images(Some(&[])));
        let text_only = vec![json!({"role":"user","content":"hi"})];
        assert!(!messages_have_images(Some(&text_only)));
        let image_parts = vec![json!({
            "role":"user",
            "content":[
                {"type":"text","text":"look"},
                {"type":"image_url","image_url":{"url":"https://example.com/a.png"}}
            ]
        })];
        assert!(messages_have_images(Some(&image_parts)));
        let string_content_with_image_word = vec![json!({
            "role":"user",
            "content":"please describe this image"
        })];
        assert!(!messages_have_images(Some(&string_content_with_image_word)));
    }

    #[test]
    fn build_domain_request_sets_tools_and_images_from_body_or_caps() {
        let catalog = router_core::StaticCatalog;
        let tools_body = RouteHttpRequest {
            tools: Some(vec![json!({"type":"function"})]),
            ..RouteHttpRequest::default()
        };
        let with_tools = build_domain_request(&tools_body, &catalog);
        assert!(with_tools.has_tools);
        assert!(!with_tools.has_images);

        let caps_body = RouteHttpRequest {
            capabilities: Some(vec!["IMAGES".into(), "tools".into()]),
            ..RouteHttpRequest::default()
        };
        let with_caps = build_domain_request(&caps_body, &catalog);
        assert!(with_caps.has_tools);
        assert!(with_caps.has_images);

        let image_msgs = RouteHttpRequest {
            messages: Some(vec![json!({
                "role":"user",
                "content":[{"type":"input_image","image":"…"}]
            })]),
            ..RouteHttpRequest::default()
        };
        let with_msgs = build_domain_request(&image_msgs, &catalog);
        assert!(with_msgs.has_images);
        assert!(!with_msgs.has_tools);
    }

    #[test]
    fn select_strategy_accepts_aliases_and_rejects_unknown() {
        let routing = RouteServices::default();
        assert!(select_strategy(&routing, "stub").is_ok());
        assert!(select_strategy(&routing, "baseline").is_ok());
        assert!(select_strategy(&routing, "hmm").is_ok());
        assert!(select_strategy(&routing, "hmm_stub").is_ok());
        assert!(select_strategy(&routing, "nope").is_err());
    }

    #[test]
    fn resolve_strategy_name_falls_back_on_empty_body_or_header() {
        // Deleting `!` on empty checks would treat "" as a real strategy.
        let body_empty = RouteHttpRequest {
            strategy: Some("   ".into()),
            ..RouteHttpRequest::default()
        };
        let mut headers = HeaderMap::new();
        assert_eq!(resolve_strategy_name(&body_empty, &headers, "Stub"), "stub");

        headers.insert(X_ROUTER_STRATEGY, HeaderValue::from_static("  "));
        assert_eq!(
            resolve_strategy_name(&RouteHttpRequest::default(), &headers, "HMM"),
            "hmm"
        );

        let body = RouteHttpRequest {
            strategy: Some("HMM_Stub".into()),
            ..RouteHttpRequest::default()
        };
        assert_eq!(resolve_strategy_name(&body, &headers, "stub"), "hmm_stub");

        headers.insert(X_ROUTER_STRATEGY, HeaderValue::from_static("Baseline"));
        assert_eq!(
            resolve_strategy_name(&RouteHttpRequest::default(), &headers, "hmm"),
            "baseline"
        );
    }
}

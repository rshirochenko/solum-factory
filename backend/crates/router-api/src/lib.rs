//! Axum HTTP route modules for the Weave Router.

pub mod analytics;
pub mod count_tokens;
pub mod health;
pub mod model_passthrough;
pub mod models;
pub mod proxy;
pub mod responses;
pub mod route;
pub mod router;
pub mod sessions;
pub mod validate;
pub mod validated_json;

pub use health::{AppState, HealthResponse, LiveResponse, StartupResponse};
pub use proxy::{
    chat_completions, messages, X_ROUTER_BYOK_KEY, X_ROUTER_LATENCY_MS, X_ROUTER_PROVIDER,
    X_SESSION_ID,
};
pub use responses::{
    create_response, responses_router, ResponsesRequest, ResponsesResponse,
    X_ROUTER_FAILOVER_ATTEMPTS,
};
pub use route::{
    RouteHttpRequest, RouteHttpResponse, RouteServices, StrategiesResponse, X_ROUTER_MODEL,
    X_ROUTER_STRATEGY,
};
pub use router::{app_router, app_router_with_admin, app_router_without_db, build_app};
pub use sessions::{
    get_session_cost, get_session_cost_app, sessions_router, sessions_router_for_app,
    HasTelemetrySink, SessionCostResponse, SessionCostState,
};
pub use validate::{ValidateResponse, ValidatedInstallation};

//! Axum HTTP route modules for the Weave Router.

pub mod health;
pub mod inference;
pub mod route;
pub mod router;
pub mod sessions;
pub mod validate;

pub use health::{AppState, HealthResponse, LiveResponse, StartupResponse};
pub use route::{
    RouteHttpRequest, RouteHttpResponse, RouteServices, StrategiesResponse, X_ROUTER_MODEL,
    X_ROUTER_STRATEGY,
};
pub use router::{app_router, app_router_without_db};
pub use sessions::{
    get_session_cost, get_session_cost_app, sessions_router, sessions_router_for_app,
    HasTelemetrySink, SessionCostResponse, SessionCostState,
};
pub use validate::{ValidateResponse, ValidatedInstallation};

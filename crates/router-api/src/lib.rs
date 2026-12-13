//! Axum HTTP route modules for the Weave Router.

pub mod health;
pub mod router;

pub use health::{AppState, HealthResponse, LiveResponse, StartupResponse};
pub use router::{app_router, app_router_without_db};

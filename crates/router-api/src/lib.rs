//! Axum HTTP route modules for the Weave Router.

pub mod health;
pub mod inference;
pub mod router;
pub mod validate;

pub use health::{AppState, HealthResponse, LiveResponse, StartupResponse};
pub use router::{app_router, app_router_without_db};
pub use validate::{ValidateResponse, ValidatedInstallation};
